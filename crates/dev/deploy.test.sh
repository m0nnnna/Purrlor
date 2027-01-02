#!/usr/bin/env bash
# Tests for crates/deploy/purrlor and setup.sh. `docker` is a stand-in that writes down what it's asked and keeps
# volumes as folders; so are `curl`, `scp`, `systemctl`, `ufw` and `ss`. Nothing needs root or a network.
#
#   bash crates/dev/deploy.test.sh
#
# The whole thing for real, in Docker, is dev/backup.mjs.
# shellcheck disable=SC2016,SC2034 # what the checks are given is run later, and reads these then
set -u

HERE="$(cd "$(dirname "$0")" && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "${WORK:?}"' EXIT
REPO="$WORK/repo" VOLS="$WORK/vols" STUBS="$WORK/stubs" BIN="$WORK/bin"
mkdir -p "$REPO/deploy" "$STUBS" "$BIN" "$WORK/units" "$WORK/state" "$WORK/backups" "$VOLS"
cp -r "$HERE/../deploy/purrlor" "$HERE/../deploy/setup.sh" "$HERE/../deploy/compose.yml" "$HERE/../deploy/env.sh" "$HERE"/../deploy/terms.* "$HERE/../deploy/old" "$REPO/deploy/"
TERMS="$REPO/deploy/custom/terms.html"

cat > "$STUBS/docker" <<'FAKE'
#!/usr/bin/env bash
echo "docker $*" >> "$LOG"
if [ "$1" = info ]; then echo "$STAND"; exit 0; fi
if [ "$1" = run ]; then
  from="" to="" script="${*: -1}"
  for arg in "$@"; do
    case "$arg" in
      /*:/from:ro) from="${arg%:/from:ro}" ;; *:/from:ro) from="$VOLS/${arg%:/from:ro}" ;;
      /*:/to) to="${arg%:/to}" ;; *:/to) to="$VOLS/${arg%:/to}" ;;
    esac
  done
  if [ -n "$from" ]; then
    [ -z "${COPY_FAILS:-}" ] || script="${script/sync;/echo more > \/to\/more; exit 1;}"
    script="${script//\/from/$from}"
    exec bash -c "${script//\/to/$to}"
  fi
  case " $* " in *" ls -A /v ") ls -A "$VOLS/$(printf '%s' "$*" | sed -E 's/.* ([^ ]+):\/v.*/\1/')"; exit 0 ;; esac
  volume="" 
  for arg in "$@"; do case "$arg" in /*:/v|/*:/v:ro) volume="${arg%%:/v*}" ;; *:/v|*:/v:ro) volume="$VOLS/${arg%%:/v*}" ;; esac; done
  case " $* " in *"-mindepth 1 -delete ") find "$volume" -mindepth 1 -delete; exit 0 ;; esac
  mkdir -p "$volume"
  case " $* " in
    *" sh -c "*) find "$volume" -mindepth 1 -delete; exec tar -C "$volume" -xpf - ;;
    *) exec tar -C "$volume" --exclude=./tmp -cf - . ;;
  esac
fi
# What is published: a file for each image, with the commit it is of. So are `label`, the image here, `before`, the one kept
# from before, and `running`, what the server runs.
# What else is on the machine: `todays`, the Purrlor before this one, `others`, folders of servers like this, `volumes`, and
# the `ports` and `mounts` of containers.
case "$*" in
  "ps -a --filter label=com.docker.compose.service=token-server "*) cat "$STAND/todays" 2>/dev/null; exit 0 ;;
  "ps -a --filter label=com.docker.compose.service=matrix "*) sed 's/yml .*/yml m1/' "$STAND/todays" 2>/dev/null; exit 0 ;;
  "ps -a --filter label=com.docker.compose.project="*) cat "$STAND/others" 2>/dev/null; exit 0 ;;
  "ps -aq") [ ! -f "$STAND/ports" ] || echo c1; exit 0 ;;
  "volume ls -q") cat "$STAND/volumes" 2>/dev/null; exit 0 ;;
  "inspect -f "*PortBindings*) cat "$STAND/ports"; exit 0 ;;
  "inspect -f "*Mounts*) cat "$STAND/mounts" 2>/dev/null; exit 0 ;;
esac
case "$1 $2" in
  "manifest inspect") [ -f "$STAND/registry/${3##*:}" ]; exit ;;
  "pull -q") mkdir -p "$STAND/pulled"; cp "$STAND/registry/${3##*:}" "$STAND/pulled/" 2>/dev/null && exit 0; echo "Error response from daemon: manifest unknown" >&2; exit 1 ;;
  "image inspect") case "$5" in *:sha-*) cat "$STAND/pulled/${5##*:}" 2>/dev/null ;; *:before) cat "$STAND/before" 2>/dev/null ;; *) cat "$STAND/label" 2>/dev/null ;; esac; exit ;;
  "inspect -f") case "$3" in *RestartCount*) cat "$STAND/restarts" 2>/dev/null || echo 0 ;; *) echo sha256:running ;; esac; exit 0 ;;
  "tag sha256:running") cp "$STAND/running" "$STAND/before"; exit ;;
  "tag "*:latest) cp "$STAND/label" "$STAND/before" 2>/dev/null; exit ;;
  "tag "*:before) cp "$STAND/before" "$STAND/label"; exit ;;
  "rmi "*:before) rm -f "$STAND/before"; exit 0 ;;
  "rmi ghcr.io"*) rm -f "$STAND/pulled/${2##*:}"; exit 0 ;;
  "tag ghcr.io"*) cp "$STAND/pulled/${2##*:}" "$STAND/label"; exit 0 ;;
  "load -q") [ -z "${LOAD_FAILS:-}" ] || exit 1; gzip -dc "$4" > "$STAND/loaded"; exit 0 ;;
  "tag purrlor-server:pushed") cp "$STAND/loaded" "$STAND/label"; exit 0 ;;
  "save purrlor-server:pushed") cat "$STAND/built"; exit 0 ;;
esac
if [ "$1" = build ]; then
  for arg in "$@"; do case "$arg" in purrlor.commit=*) echo "${arg#*=}" > "$STAND/built" ;; esac; done
  exit 0
fi
[ "$1" = compose ] || exit 0
shift
while [ $# -gt 0 ]; do case "$1" in -f|--env-file|--project-directory) shift 2 ;; *) break ;; esac; done
case "$*" in
  "ps -q --status running purrlor") [ -z "${SERVER_UP:-}" ] || echo abc ;;
  "ps -q purrlor") [ ! -f "$STAND/running" ] || echo abc ;;
  build) [ -z "${BUILD_FAILS:-}" ] || exit 1; echo "${PURRLOR_COMMIT:-}" > "$STAND/label" ;;
  "up -d"*) [ ! -f "$STAND/label" ] || cp "$STAND/label" "$STAND/running" ;;
  *"from _sqlx_migrations"*) echo "${MIGRATED:-0}" ;;
  *"pg_dump"*) [ -z "${DUMP_FAILS:-}" ] || exit 1; cat "$VOLS/database" ;;
  *"pg_restore --list"*) grep -q DATABASE ;;
  *"pg_restore "*) [ -z "${RESTORE_FAILS:-}" ] || exit 1; cat > "$VOLS/database" ;;
  *"purrlor-server account"*) cat > "$VOLS/typed" ;;
  *"purrlor-server status"*) echo "admins     ${ADMINS:-0}" ;;
  *"purrlor-server errors recent") printf 'server %s\nweb %s\n' "${ERRORS:-0}" "${WEB_ERRORS:-0}" ;;
  *"purrlor-server streams files"*) printf 'kept/%032d/0.mp4\n../../etc/passwd\nkept/%032d/1.mp4\n' 0 0 ;;
  *"purrlor-server streams chat"*) echo '{"text":"hi"}' ;;
  "cp purrlor:"*) : > "${*: -1}" ;;
  *"purrlor-server relay") echo "${RELAY:-Nobody has chosen a relay for this server yet.}" ;;
esac
exit 0
FAKE
cat > "$STUBS/curl" <<'FAKE'
#!/usr/bin/env bash
echo "curl $*" >> "$LOG"
[ -z "${CURL_FAILS:-}" ] || exit 1
# A version that doesn't answer.
case "$*" in *"/healthz") ! cmp -s "$STAND/running" "$STAND/broken" || exit 1 ;; esac
case "$*" in
  *"/api/v1/live") printf '%s' "${LIVE:-101}" ;;
  *"%{http_code}"*) printf 200 ;;
  *"/api/v1/server") echo '{"domain":"chat.example"}' ;;
  *"/healthz") echo ok ;;
  *) echo "${CALLS_SAY:-OK}" ;;
esac
FAKE
cat > "$STUBS/scp" <<'FAKE'
#!/usr/bin/env bash
echo "scp $*" >> "$LOG"
[ -z "${SCP_FAILS:-}" ]
FAKE
cat > "$STUBS/ufw" <<'FAKE'
#!/usr/bin/env bash
if [ "$1" = status ]; then echo "Status: ${UFW:-inactive}"; else echo "ufw $*" >> "$LOG"; fi
FAKE
printf '#!/bin/sh\necho "systemctl $*" >> "$LOG"\n' > "$STUBS/systemctl"
printf '#!/bin/sh\nexit 0\n' > "$STUBS/ss"
cat > "$STUBS/ip" <<'FAKE'
#!/bin/sh
case "$*" in
  *"addr show"*) printf '1: lo    inet 127.0.0.1/8 scope host lo\n2: eth0    inet %s/24 scope global eth0\n' "${MY_IP:-203.0.113.7}" ;;
  *) echo "1.1.1.1 via 10.0.0.1 dev eth0 src ${MY_IP:-203.0.113.7} uid 0" ;;
esac
FAKE
chmod +x "$STUBS"/*

export WORK STAND="$WORK" VOLS LOG="$WORK/log" PATH="$STUBS:$PATH"
export PURRLOR_ENV_FILE="$WORK/env" PURRLOR_BACKUP_DIR="$WORK/backups" PURRLOR_STATE_DIR="$WORK/state"
export PURRLOR_SYSTEMD_DIR="$WORK/units" PURRLOR_CRON_D="$WORK/no-cron" PURRLOR_PERIODIC="$WORK/no-periodic" PURRLOR_BIN_DIR="$BIN" PURRLOR_NO_ROOT=1
export PURRLOR_ANSWER_WAIT=0 PURRLOR_ALERT_WAIT=0 PURRLOR_ALERT_DISK=101
unset COMPOSE_PROJECT_NAME PURRLOR_CUSTOM_DIR

fails=0 passes=0 out=""
ok() { passes=$((passes + 1)); }
no() { fails=$((fails + 1)); echo "FAIL $1"; [ -z "${2:-}" ] || printf '%s\n' "$2" | sed 's/^/     /' | tail -15; }
check() { local what="$1"; if eval "$2"; then ok; else no "$what" "$out"; fi; }
# run ARGS... -> purrlor, with no terminal; what it says is in $out.
run() { out="$("$REPO/deploy/purrlor" "$@" 2>&1 </dev/null)"; }
reset_log() { : > "$LOG"; }
line_of() { grep -n -- "$1" "$LOG" | head -n1 | cut -d: -f1; }
env_is() { grep -qx "$1=$2" "$PURRLOR_ENV_FILE"; }

# --- setup ---------------------------------------------------------------------------------------

# The Purrlor before this one is installed.
ln -s /bin/true "$BIN/purrlor"
reset_log
out="$(SETUP_DOMAIN=Purr.Example SETUP_HTTPS=here SETUP_CALLS=yes SETUP_STREAMS=no SETUP_ADMIN=luna \
  SETUP_ADMIN_PASSWORD='not on any command line' SETUP_BACKUPS=yes UFW=active SETUP_FIREWALL=yes \
  bash "$REPO/deploy/setup.sh" 2>&1 </dev/null)"; code=$?
check "setup finishes" '[ $code -eq 0 ]'
check "the name is lowercased" 'env_is PURRLOR_DOMAIN purr.example'
check "beside another purrlor it is purrlor-next" '[ -L "$BIN/purrlor-next" ] && [ "$(readlink "$BIN/purrlor")" = /bin/true ]'
check "with ports of its own" 'env_is PURRLOR_PORT 8180 && env_is PURRLOR_LIVEKIT_PORT 7980 && env_is PURRLOR_RTC_TCP 7981'
check "its own compose project" 'env_is COMPOSE_PROJECT_NAME purrlor-next'
check "settings are private" '[ "$(stat -c %a "$PURRLOR_ENV_FILE")" = 600 ]'
check "secrets are long" 'grep -Eqx "POSTGRES_PASSWORD=[0-9a-f]{64}" "$PURRLOR_ENV_FILE" && grep -Eqx "PURRLOR_LIVEKIT_SECRET=[0-9a-f]{64}" "$PURRLOR_ENV_FILE"'
check "profiles" 'env_is COMPOSE_PROFILES https,calls,streams'
check "it says what a relay is, and uses the usual one" 'grep -q "purrlor-server relay add purr.meowops.net" "$LOG" && echo "$out" | grep -q "nothing that people write"'
check "no relay for calls unless one asks for it" '! grep -q PURRLOR_TURN "$PURRLOR_ENV_FILE" && ! grep -q "3479/udp" "$LOG"'
check "calls have a name and an address" 'env_is PURRLOR_LIVEKIT wss://calls.purr.example && env_is PURRLOR_LIVEKIT_IP 203.0.113.7'
check "streams wait to be switched on in the app" 'env_is PURRLOR_STREAMS_START off && env_is PURRLOR_STREAMS rtmp://purr.example:1936/live && env_is PURRLOR_MEDIAMTX_IP 203.0.113.7 && grep -Eqx "PURRLOR_MEDIAMTX_SECRET=[0-9a-f]{64}" "$PURRLOR_ENV_FILE"'
check "the firewall is opened, SSH first" '[ "$(line_of "ufw allow OpenSSH")" -lt "$(line_of "ufw allow 443/tcp")" ] && grep -q "ufw allow 7982/udp" "$LOG"'
check "the password goes in on standard input only" '[ "$(cat "$VOLS/typed")" = "not on any command line" ] && ! grep -q "not on any" "$LOG"'
check "nothing secret is printed" '! grep -qF "$(sed -n "s/^POSTGRES_PASSWORD=//p" "$PURRLOR_ENV_FILE")" <<<"$out" && ! grep -q "not on any" <<<"$out"'
check "terms to write one's own in, and it says that they are the sample" 'cmp -s "$TERMS" "$REPO/deploy/terms.html" && grep -q "still the sample" <<<"$out"'
check "which the server, somebody else there, can read" '[ "$(stat -c %a "$TERMS")" = 644 ] && [ "$(stat -c %a "$REPO/deploy/custom")" = 755 ]'
run info; check "and so does info" 'grep -q "terms *still the sample" <<<"$out"'
echo "<main>our terms v1</main>" > "$TERMS"
check "a nightly backup" '[ -f "$WORK/units/purrlor-next-backup.timer" ]'
before="$(sort "$PURRLOR_ENV_FILE" | grep -v PURRLOR_BACKUP_KEEP)"
reset_log
out="$(ADMINS=1 RELAY="This server uses no relay." SETUP_BACKUPS=no bash "$REPO/deploy/setup.sh" 2>&1 </dev/null)"; code=$?
check "again, with nothing asked" '[ $code -eq 0 ]'
check "again changes nothing" '[ "$(sort "$PURRLOR_ENV_FILE" | grep -v PURRLOR_BACKUP_KEEP)" = "$before" ]'
check "nor the terms" 'grep -q "our terms v1" "$TERMS" && grep -q "your own Terms of Service" <<<"$out" && ! grep -q "still the sample" <<<"$out"'
check "and makes no second admin" '! grep -q "purrlor-server account" "$LOG"'
check "and leaves the relay as it was chosen" '! grep -Eq "purrlor-server relay (add|on|none)" "$LOG"'
out="$(SETUP_DOMAIN=other.example bash "$REPO/deploy/setup.sh" 2>&1 </dev/null)"; code=$?
check "the name can't be changed" '[ $code -ne 0 ] && env_is PURRLOR_DOMAIN purr.example'
cp "$PURRLOR_ENV_FILE" "$WORK/env.set-up"
rm "${BIN:?}/purrlor" "${BIN:?}/purrlor-next"
out="$(PURRLOR_ENV_FILE="$WORK/env2" SETUP_DOMAIN=two.example SETUP_HTTPS=front SETUP_CALLS=no SETUP_STREAMS=yes SETUP_IP=203.0.113.9 \
  SETUP_RELAY=none SETUP_SIGN_UP=on SETUP_ADMIN=luna SETUP_ADMIN_PASSWORD=password1 SETUP_BACKUPS=no UFW=active SETUP_FIREWALL=yes bash "$REPO/deploy/setup.sh" 2>&1 </dev/null)"; code=$?
check "alone it is purrlor, on the usual ports" '[ $code -eq 0 ] && [ -L "$BIN/purrlor" ] && grep -qx PURRLOR_PORT=8080 "$WORK/env2"'
check "behind a proxy it says which headers" 'grep -q X-Forwarded-For <<<"$out" && ! grep -q "ufw allow 443" "$LOG"'
check "no relay, if that is what one says" 'grep -q "purrlor-server relay none" "$LOG" && ! grep -q "two.example.*relay add" "$LOG"'
rm "${BIN:?}/purrlor"
out="$(PURRLOR_ENV_FILE="$WORK/env3" SETUP_DOMAIN=purr.meowops.net SETUP_HTTPS=front SETUP_CALLS=no SETUP_STREAMS=no SETUP_ADMIN=luna SETUP_ADMIN_PASSWORD=password1 \
  SETUP_BACKUPS=no SETUP_FIREWALL=no bash "$REPO/deploy/setup.sh" 2>&1 </dev/null)"; code=$?
check "the usual relay is one itself" '[ $code -eq 0 ] && grep -q "purrlor-server relay on" "$LOG"'
# nginx on another machine of the network, and this one behind a router.
rm "${BIN:?}/purrlor"
home() { PURRLOR_ENV_FILE="$WORK/env4" MY_IP=192.168.1.20 SETUP_DOMAIN=home.example SETUP_HTTPS=front SETUP_CALLS=yes SETUP_CALLS_DOMAIN=talk.home.example SETUP_STREAMS=no \
  SETUP_RELAY=none SETUP_ADMIN=luna SETUP_ADMIN_PASSWORD=password1 SETUP_BACKUPS=no SETUP_FIREWALL=no "$@" bash "$REPO/deploy/setup.sh" 2>&1 </dev/null; }
out="$(home env SETUP_BIND=0.0.0.0 SETUP_IP=203.0.113.9)"; code=$?
check "not open to everyone without HTTPS" '[ $code -ne 0 ] && grep -q "no HTTPS on that port" <<<"$out"'
out="$(home env SETUP_BIND=192.168.1.99 SETUP_IP=203.0.113.9)"; code=$?
check "nor at another machine's address" '[ $code -ne 0 ] && grep -q "It has: 127.0.0.1 192.168.1.20" <<<"$out"'
out="$(home env SETUP_BIND=192.168.1.20)"; code=$?
check "a private address is never taken for the public one" '[ $code -ne 0 ] && grep -q "behind a router (192.168.1.20)" <<<"$out" && ! grep -q "LIVEKIT_IP=192" "$WORK/env4"'
out="$(home env SETUP_IP=203.0.113.9)"; code=$?
check "the proxy's side of it" '[ $code -eq 0 ] && grep -qx PURRLOR_BIND=192.168.1.20 "$WORK/env4" && grep -q "http://192.168.1.20:8080/healthz" "$LOG"'
check "and what nginx needs" '[ "$(grep -c "proxy_pass http://192.168.1.20:8080;" "$REPO/deploy/nginx.conf")" = 2 ] && grep -q "proxy_pass http://192.168.1.20:7880;" "$REPO/deploy/nginx.conf" && grep -q "server_name home.example talk.home.example;" "$REPO/deploy/nginx.conf"'
cp "$REPO/deploy/nginx.conf" "${KEEP_NGINX:-/dev/null}"
out="$(home env SETUP_TURN=yes)"; code=$?
check "a relay for calls: one port more" '[ $code -eq 0 ] && grep -qx PURRLOR_TURN_UDP=3478 "$WORK/env4" && grep -q "7882/udp 3478/udp" <<<"$out" && ! grep -q "PURRLOR_TURN=." "$WORK/env4" && [ ! -e "$REPO/deploy/turn.conf" ]'
out="$(home env SETUP_TURN_DOMAIN=turn.home.example)"; code=$?
check "with a name, at port 443 too, through nginx" '[ $code -eq 0 ] && grep -qx PURRLOR_TURN=turn.home.example "$WORK/env4" && grep -q "proxy_pass 192.168.1.20:5349;" "$REPO/deploy/turn.conf"'
out="$(home env)"; code=$?
check "it stays as it was chosen" '[ $code -eq 0 ] && grep -qx PURRLOR_TURN=turn.home.example "$WORK/env4" && grep -qx PURRLOR_TURN_UDP=3478 "$WORK/env4"'
out="$(home env SETUP_TURN=no)"; code=$?
check "until one says no" '[ $code -eq 0 ] && ! grep -q "PURRLOR_TURN[A-Z_]*=." "$WORK/env4" && ! grep -q "3478/udp" <<<"$out"'
check "streams" 'grep -qx PURRLOR_STREAMS=rtmp://two.example/live "$WORK/env2" && grep -qx PURRLOR_STREAMS_START=on "$WORK/env2" && grep -qx COMPOSE_PROFILES=streams "$WORK/env2"'

# --- beside the Purrlor before this one ----------------------------------------------------------

rm -f "${BIN:?}/purrlor" "$BIN/purrlor-next"
OLD="$WORK/old purrlor"; mkdir -p "$OLD/deploy" "$WORK/matrix" "$WORK/images"
echo "PURRLOR_LIVEKIT_URL=wss://livekit.purr.example" > "$OLD/.env"; printf "commit=abc\nfile=x.tar.gz\n" > "$WORK/images/image.txt"
head -c 3000000 /dev/zero > "$WORK/matrix/db"
echo "$OLD/deploy/docker-compose.yml 192.168.1.20:3001->3001/tcp" > "$WORK/todays"
echo "$WORK/matrix" > "$WORK/mounts"
printf '8180 80/tcp\n7981 7981/tcp\n7982 7982/udp\n1936 1936/udp\n' > "$WORK/ports"
echo abc > "$WORK/label"
beside() { rm -f "$WORK/env7"; echo abc > "$WORK/label"; again "$@"; }
again() {
  reset_log
  out="$(env PURRLOR_ENV_FILE="$WORK/env7" MY_IP=192.168.1.20 SETUP_IMAGES="$WORK/images" SETUP_DOMAIN=purr.two.example SETUP_ORIGIN=new.purr.two.example SETUP_HTTPS=front SETUP_CALLS=yes SETUP_STREAMS=no \
    SETUP_IP=203.0.113.9 SETUP_RELAY=none SETUP_BACKUPS=no SETUP_FIREWALL=no "$@" bash "$REPO/deploy/setup.sh" 2>&1 </dev/null)"; code=$?
}
beside SETUP_ROOM=skip
check "beside today's Purrlor, whose command may be missing" '[ $code -eq 0 ] && grep -q "runs here too, in $OLD" <<<"$out" && [ -L "$BIN/purrlor-next" ] && [ ! -e "$BIN/purrlor" ]'
at() { grep -qx "$1" "$WORK/env7"; }
check "it takes none of its ports, nor of anything else that stands still" 'at PURRLOR_PORT=8181 && at PURRLOR_RTC_TCP=7982 && at PURRLOR_RTC_UDP=7983 && at PURRLOR_RTMP_PORT=1936'
check "it is reached where that one is" 'at PURRLOR_BIND=192.168.1.20'
check "it is tried at an address of its own, which is the one in nginx.conf" 'at PURRLOR_ORIGIN=https://new.purr.two.example && at PURRLOR_TRIAL=https://new.purr.two.example && grep -q "server_name new.purr.two.example;" "$REPO/deploy/nginx.conf" && ! grep -q "server_name purr.two.example" "$REPO/deploy/nginx.conf"'
check "calls get a name that the certificate for the others covers" 'at PURRLOR_LIVEKIT=wss://calls-purr.two.example'
check "no account is made, which could be in the way, and it says how to become an admin" '! grep -q "purrlor-server account" "$LOG" && grep -q "user admin <your name>" <<<"$out" && at PURRLOR_SIGN_UP=off'
check "nginx for the day, with both machines in it" 'grep -q "server_name purr.two.example;" "$REPO/deploy/switch/new.conf" && grep -q "include purrlor-beside.conf;" "$REPO/deploy/switch/new.conf" && grep -q "return 301 https://purr.two.example" "$REPO/deploy/switch/new.conf" && [ "$(grep -c "http://192.168.1.20:\(8080\|3001\);" "$REPO/deploy/switch/beside.conf")" = 3 ] && cmp -s "$REPO/deploy/switch/trial.conf" "$REPO/deploy/nginx.conf" && sh -n "$REPO/deploy/switch/nginx.sh"'
check "nothing of today's is touched" '! grep -q "$OLD" "$LOG" && ! grep -Eq "prune|docker (stop|rm|restart)" "$LOG" && [ "$(ls "$OLD")" = deploy ]'
before="$(sort "$WORK/env7")"; again SETUP_ROOM=skip
check "again: as it was" '[ $code -eq 0 ] && [ "$(sort "$WORK/env7")" = "$before" ]'
again SETUP_RTC_TCP=17981 SETUP_RTC_UDP=7982
check "a port that is taken" '[ $code -ne 0 ] && grep -q "Port 7982 is taken" <<<"$out"'
again SETUP_RTC_TCP=17981 SETUP_WEBRTC_PORT=18190
check "ports of one's choice, for a router that has given the usual ones away" '[ $code -eq 0 ] && at PURRLOR_RTC_TCP=17981 && at PURRLOR_WEBRTC_PORT=18190 && grep -q "17981/tcp 7983/udp 1936/tcp 18190/udp" <<<"$out"'
printf 'rtc:\n  udp_port: 7882\n# turn:\n#   enabled: true\nlogging:\n  enabled: true\n' > "$OLD/deploy/livekit.yaml"; beside SETUP_ROOM=skip
check "no relay for calls, as today's has none" '[ $code -eq 0 ] && ! grep -q PURRLOR_TURN "$WORK/env7"'
printf 'turn:\n  enabled: true\n  udp_port: 3478\nkeys:\n' > "$OLD/deploy/livekit.yaml"; beside SETUP_ROOM=skip
check "one if today's has one, at a port of its own" '[ $code -eq 0 ] && at PURRLOR_TURN_UDP=3479 && ! grep -q "PURRLOR_TURN=." "$WORK/env7"'
rm "$OLD/deploy/livekit.yaml"
beside SETUP_ROOM=skip SETUP_CALLS_DOMAIN=livekit.purr.example; check "not today's name for calls" '[ $code -ne 0 ] && grep -q "has its calls" <<<"$out"'
beside SETUP_ROOM=skip SETUP_ORIGIN=purr.two.example; check "nor its address" '[ $code -ne 0 ] && grep -q "leads to the old one until the switch" <<<"$out"'
cat > "$STUBS/du" <<'FAKE'
#!/bin/sh
echo "${HOLDS:-0}	x"
FAKE
chmod +x "$STUBS/du"
beside HOLDS=900000000000
check "no room: how much is missing, before anything is fetched" '[ $code -ne 0 ] && grep -Eq "[0-9.]+ GB are missing there. Nothing was changed" <<<"$out" && ! grep -q "docker \(load\|pull\|compose\)  *[^v]" <<<"$(grep -v "compose version" "$LOG")" && ! grep -q PURRLOR_DOMAIN "$WORK/env7" 2>/dev/null'
rm "$STUBS/du"
beside SETUP_ROOM=skip SETUP_IMAGES=; check "it isn't built there, unless one says so" '[ $code -ne 0 ] && grep -q "push.sh" <<<"$out" && ! grep -q " build" "$LOG"'
# The same in the very folder that today's runs from.
git init -q "$WORK/old-clone"; mkdir -p "$WORK/old-clone/crates" "$WORK/old-clone/deploy"; cp -r "$REPO/deploy" "$WORK/old-clone/crates/"
echo "$WORK/old-clone/deploy/docker-compose.yml 192.168.1.20:3001->3001/tcp" > "$WORK/todays"
rm "$BIN/purrlor-next"
out="$(PURRLOR_ENV_FILE="$WORK/env7b" SETUP_DOMAIN=x.example bash "$WORK/old-clone/crates/deploy/setup.sh" 2>&1 </dev/null)"; code=$?
check "never from the folder that today's runs from" '[ $code -ne 0 ] && grep -q "a folder of its own: git clone" <<<"$out" && [ ! -e "$WORK/env7b" ]'
rm "$WORK/todays" "$WORK/ports" "$WORK/mounts"

# The day itself.
next() { out="$(PURRLOR_ENV_FILE="$WORK/env7" "$REPO/deploy/purrlor" "$@" 2>&1 </dev/null)"; code=$?; }
beside SETUP_OLD=yes; check "an old one that runs elsewhere" '[ $code -eq 0 ] && at PURRLOR_ORIGIN=https://new.purr.two.example'
next switch; check "no switch before anything came over" '[ $code -ne 0 ] && grep -q "Nothing was brought over" <<<"$out"'
echo PURRLOR_OLD_SERVER=http://old:8008 >> "$WORK/env7"
next switch; check "nor without an admin" '[ $code -ne 0 ] && grep -q "Nobody is an admin" <<<"$out" && at PURRLOR_ORIGIN=https://new.purr.two.example'
ADMINS=1 next switch; check "the switch" '[ $code -eq 0 ] && at PURRLOR_ORIGIN=https://purr.two.example && at PURRLOR_OLD_APP=on && tail -n 5 "$LOG" | grep -q "up -d"'
next switch back; check "and back" '[ $code -eq 0 ] && at PURRLOR_ORIGIN=https://new.purr.two.example && at PURRLOR_OLD_APP='
run switch; check "a server that didn't take over from any has nothing to switch" 'grep -q "nothing to switch" <<<"$out"'
reset_log; run restart purrlor; check "a restart reads what changed in .env" '[ "$(line_of "up -d --no-deps purrlor")" -lt "$(line_of "restart purrlor")" ]'

next import "$WORK/log"; check "with people on it, nothing is brought over them" 'grep -q "only\|beside it" <<<"$out"'
# import.sh looks for room before it unpacks anything.
cp "$HERE/../deploy/import.sh" "$REPO/deploy/"; echo PURRLOR_DOMAIN=x.example > "$REPO/deploy/.env"
printf '#!/bin/sh\nprintf "Filesystem 1024-blocks Used Available Capacity Mounted\\nx 9 9 2048 9%% /\\n"\n' > "$STUBS/df"; chmod +x "$STUBS/df"
head -c 3000000 /dev/zero > "$WORK/big.tar.gz"; reset_log
out="$(sh "$REPO/deploy/import.sh" "$WORK/big.tar.gz" 2>&1)"; code=$?
check "an import without room says how much is missing, and changes nothing" '[ $code -ne 0 ] && grep -q "GB are missing for unpacking the backup" <<<"$out" && ! grep -q . "$LOG" && [ "$(cat "$REPO/deploy/.env")" = PURRLOR_DOMAIN=x.example ] && [ -z "$(find "$REPO/deploy" -name ".import.*")" ]'
rm "$STUBS/df" "$REPO/deploy/.env" "$REPO/deploy/import.sh"

# Another server like this on the machine.
mkdir -p "$WORK/another"; touch "$WORK/another/compose.yml" "$WORK/another/env.sh" "$WORK/another/purrlor"
echo "$WORK/another" > "$WORK/others"
beside A=1; check "another server of the rebuild: it stops before it touches anything" '[ $code -ne 0 ] && grep -q "already, in $WORK/another" <<<"$out" && grep -q "Removing a server" <<<"$out" && [ ! -e "$WORK/env7" ]'
echo "$REPO/deploy" > "$WORK/others"; beside SETUP_OLD=yes; check "its own containers are fine" '[ $code -eq 0 ]'
rm "$WORK/others"; ln -sfn "$WORK/another/purrlor" "$BIN/purrlor-next"
beside A=1; check "also if only its command is there" '[ $code -ne 0 ] && grep -q "already, in $WORK/another" <<<"$out"'
rm "$BIN/purrlor-next"; echo purrlor-next_database > "$WORK/volumes"
beside A=1; check "or only its data" '[ $code -ne 0 ] && grep -q "volume purrlor-next_database" <<<"$out" && [ ! -e "$WORK/env7" ]'
rm "$WORK/volumes" "$WORK/label"; rm -f "${BIN:?}"/purrlor*; rm -rf "$REPO/deploy/switch"; ln -s "$REPO/deploy/purrlor" "$BIN/purrlor"

# --- doctor --------------------------------------------------------------------------------------

out="$(PURRLOR_ENV_FILE="$WORK/env4" "$REPO/deploy/purrlor" doctor 2>&1 </dev/null)"
check "the live connection and calls are there" 'grep -q "ok   the live connection" <<<"$out" && grep -q "ok   calls (wss://talk.home.example)" <<<"$out"'
out="$(PURRLOR_ENV_FILE="$WORK/env4" LIVE=400 CALLS_SAY="<title>401 Unauthorized</title>" "$REPO/deploy/purrlor" doctor 2>&1 </dev/null)"; code=$?
check "a proxy that passes on only pages, and calls that lead to another site" '[ $code -ne 0 ] && grep -q "FAIL the live connection" <<<"$out" && grep -q "FAIL calls.*: .*another site" <<<"$out" && grep -q "deploy/nginx.conf" <<<"$out"'

# --- backups -------------------------------------------------------------------------------------

mkdir -p "$VOLS/purrlor-next_keys" "$VOLS/purrlor-next_media/tmp" "$VOLS/purrlor-next_recordings"
echo "DATABASE then" > "$VOLS/database"
echo key > "$VOLS/purrlor-next_keys/secret.key"
echo cat > "$VOLS/purrlor-next_media/cat"
echo half > "$VOLS/purrlor-next_media/tmp/upload"
echo film > "$VOLS/purrlor-next_recordings/film"

only() { find "$WORK/backups" -maxdepth 1 -name "purrlor-next-$1*.tar.gz" | sort; }
reset_log
run backup; code=$?
file="$(only 2)"
check "a backup" '[ $code -eq 0 ] && [ -f "$file" ]'
check "that nobody else can read" '[ "$(stat -c %a "$file")" = 600 ]'
inside="$(tar -tzf "$file" | sort | tr '\n' ' ')"
check "with all its parts, and no replays" '[ "$inside" = "./ ./MANIFEST ./SHA256SUMS ./database.dump ./env ./keys.tar ./media.tar ./terms.html " ]'
check "the database is copied before the files" '[ "$(line_of pg_dump)" -lt "$(line_of "_media:/v:ro")" ]'
check "half-finished uploads are left out" '! tar -xzOf "$file" ./media.tar | tar -t | grep -q upload'
rm "${file:?}"
run backup --replays; file="$(only 2)"
check "replays when asked" 'tar -tzf "$file" | grep -qx ./recordings.tar'
rm "${file:?}"
DUMP_FAILS=1 run backup; code=$?
check "no database, no backup" '[ $code -ne 0 ] && [ -z "$(find "$WORK/backups" -mindepth 1)" ]'

run backup; file="$(only 2)"
echo "DATABASE now" > "$VOLS/database"
echo dog > "$VOLS/purrlor-next_media/dog"
echo "<main>our terms v2</main>" > "$TERMS"
rm "${VOLS:?}/purrlor-next_media/cat"

# --- restore -------------------------------------------------------------------------------------

head -c 100 "$file" > "$WORK/damaged.tar.gz"
reset_log
run restore "$WORK/damaged.tar.gz" --yes; code=$?
check "a damaged backup changes nothing" '[ $code -ne 0 ] && ! grep -q "stop\|drop schema" "$LOG" && [ -f "$VOLS/purrlor-next_media/dog" ]'
# One whose parts were changed after it was made.
mkdir "$WORK/bad" && tar -xzf "$file" -C "$WORK/bad" && echo PURRLOR_DOMAIN=evil.example >> "$WORK/bad/env" && tar -czf "$WORK/changed.tar.gz" -C "$WORK/bad" .
run restore "$WORK/changed.tar.gz" --yes; code=$?
check "a changed one too" '[ $code -ne 0 ] && ! grep -q "drop schema" "$LOG"'
tar -czf "$WORK/other.tar.gz" -C "$WORK/units" .
run restore "$WORK/other.tar.gz" --yes; code=$?
check "and another kind of archive" '[ $code -ne 0 ] && ! grep -q "drop schema" "$LOG"'
run restore "$file"; code=$?
check "it asks first" '[ $code -ne 0 ] && ! grep -q "drop schema" "$LOG" && [ -z "$(only before)" ]'

# This machine has since been given other ports and an alert address, and the server another setting.
sed -i 's/^PURRLOR_PORT=.*/PURRLOR_PORT=9999/; s/^POSTGRES_PASSWORD=.*/POSTGRES_PASSWORD=this-machines/; s/^PURRLOR_SIGN_UP=.*/PURRLOR_SIGN_UP=on/' "$PURRLOR_ENV_FILE"
reset_log
run restore "$file" --yes; code=$?
check "a restore" '[ $code -eq 0 ]'
check "the database is back" 'grep -q "DATABASE then" "$VOLS/database"'
check "the files are as they were" '[ -f "$VOLS/purrlor-next_media/cat" ] && [ ! -f "$VOLS/purrlor-next_media/dog" ]'
check "the terms are back, for the server to read" 'grep -q "our terms v1" "$TERMS" && [ "$(stat -c %a "$TERMS")" = 644 ]'
check "settings come back" 'env_is PURRLOR_SIGN_UP off'
check "this machine keeps its own" 'env_is PURRLOR_PORT 9999 && env_is POSTGRES_PASSWORD this-machines'
undo="$(only before)"
check "how things were is saved first" '[ -f "$undo" ] && tar -xzOf "$undo" ./database.dump | grep -q now'
check "stopped, database, files, restored, started: in that order" \
  '[ "$(line_of " stop$")" -lt "$(line_of "drop schema")" ] && [ "$(line_of "drop schema")" -lt "$(line_of "pg_restore -U")" ] &&
   [ "$(line_of "pg_restore -U")" -lt "$(line_of "purrlor-server restored")" ] && [ "$(line_of "purrlor-server restored")" -lt "$(line_of " up -d$")" ]'
reset_log
RESTORE_FAILS=1 run restore "$file" --yes; code=$?
check "a restore that fails says how to go back, and doesn't start" '[ $code -ne 0 ] && grep -q "restore .*before-restore" <<<"$out" && ! grep -q " up -d$" "$LOG"'
check "no working folders are left" '[ -z "$(find "$WORK" -name ".purrlor-*")" ]'

# --- nightly, copies and alerts ------------------------------------------------------------------

cp "$WORK/env.set-up" "$PURRLOR_ENV_FILE"
rm -f "${WORK:?}"/backups/*
run backup schedule daily 2; code=$?
check "scheduled" '[ $code -eq 0 ] && grep -q "backup run-scheduled" "$WORK/units/purrlor-next-backup.service" && env_is PURRLOR_BACKUP_KEEP 2'
for day in 1 2 3; do : > "$WORK/backups/purrlor-next-auto-2020010$day-000000.tar.gz"; done
: > "$WORK/backups/purrlor-next-20200101-000000.tar.gz"
run backup run-scheduled
check "the newest are kept, and what was made by hand" '[ "$(only auto | wc -l)" -eq 2 ] && [ -f "$WORK/backups/purrlor-next-20200101-000000.tar.gz" ]'
run alerts https://ntfy.sh/topic
check "alerts on" '[ -f "$WORK/units/purrlor-next-alerts.timer" ] && env_is PURRLOR_ALERT_URL https://ntfy.sh/topic'
DUMP_FAILS=1 run backup run-scheduled
reset_log
run alerts check
check "a failed night is told" 'grep -q "backup failed" "$LOG"'
reset_log
run alerts check
check "and only once" '! grep -q ntfy "$LOG"'
run backup run-scheduled
reset_log
run alerts check
check "and when it's fine again" 'grep -q "Fine again" "$LOG"'
reset_log
SCP_FAILS=1 run backup copy-to me@host:/backups; code=$?
check "a copy that can't be made isn't set up" '[ $code -ne 0 ] && ! grep -q "^PURRLOR_BACKUP_COPY_TO=." "$PURRLOR_ENV_FILE"'
run backup copy-to me@host:/backups
run backup run-scheduled
check "each night is copied" 'grep -q "scp .*auto.*me@host:/backups/" "$LOG"'
run backup copy-to "-oProxyCommand=x@h:/"; code=$?
check "an option isn't an address" '[ $code -ne 0 ]'
run backup schedule off
check "off" '[ ! -f "$WORK/units/purrlor-next-backup.timer" ]'

# --- without systemd ------------------------------------------------------------------------------

alpine() { out="$(PURRLOR_SYSTEMD_DIR="$WORK/no-units" PURRLOR_PERIODIC="$WORK/periodic" "$REPO/deploy/purrlor" "$@" 2>&1 </dev/null)"; }
mkdir "$WORK/periodic"
printf '#!/bin/sh\necho "$(basename "$0") $*" >> "$LOG"\n' > "$STUBS/rc-update"; cp "$STUBS/rc-update" "$STUBS/rc-service"; chmod +x "$STUBS"/rc-*
reset_log
alpine backup schedule daily; code=$?
check "on Alpine, in a folder that its cron runs" '[ $code -eq 0 ] && [ -x "$WORK/periodic/daily/purrlor-next-backup" ] && grep -q "rc-service crond start" "$LOG"'
alpine backup schedule; check "and it knows" 'grep -q "backups are on" <<<"$out"'
rm -f "${WORK:?}"/backups/*; "$WORK/periodic/daily/purrlor-next-backup" 2>/dev/null
check "what lies there makes one" '[ "$(only auto | wc -l)" -eq 1 ] || grep -q "Permission denied\|cannot create\|can.t create" <<<"$("$WORK/periodic/daily/purrlor-next-backup" 2>&1)"'
alpine alerts https://ntfy.sh/topic; check "alerts as often as that goes" '[ -x "$WORK/periodic/15min/purrlor-next-alerts" ]'
alpine alerts off; alpine backup schedule off
check "and off again" '[ -z "$(find "$WORK/periodic" -type f)" ]'
rm "$STUBS"/rc-*

# --- the settings --------------------------------------------------------------------------------

set_it() { out="$(ENV_FILE="$1" bash -euc 'die() { echo "$*" >&2; exit 1; }; . "$0"; env_set "$1" "$2"' "$REPO/deploy/env.sh" "$2" "$3" 2>&1)"; }
printf 'A=1\nB=2\n' > "$WORK/kept"; chmod 600 "$WORK/kept"; ln -s "$WORK/kept" "$WORK/linked"
set_it "$WORK/linked" A 3; check "a link to the settings stays one" '[ -L "$WORK/linked" ] && [ "$(tr "\n" " " < "$WORK/kept")" = "B=2 A=3 " ] && [ "$(stat -c %a "$WORK/kept")" = 600 ]'
printf 'A=1\n' > "$WORK/kept"; set_it "$WORK/kept" A 2; check "the only one" '[ "$(cat "$WORK/kept")" = A=2 ]'
# A disk that is full: nothing may be written any more.
printf '#!/bin/sh\nexit 1\n' > "$STUBS/mv"; chmod +x "$STUBS/mv"
set_it "$WORK/kept" A 4; code=$?; rm "$STUBS/mv"
check "what can't be written changes nothing, and leaves nothing" '[ $code -ne 0 ] && grep -q "as it was" <<<"$out" && [ "$(cat "$WORK/kept")" = A=2 ] && [ -z "$(ls "$WORK" | grep "^kept\.")" ]'
set_it "$WORK/kept" B "$(head -c 20000 /dev/zero | tr '\0' x)"
cp "$WORK/kept" "$WORK/kept.was"; out="$(trap '' XFSZ; ulimit -f 1; ENV_FILE="$WORK/kept" bash -euc 'die() { echo "$*" >&2; exit 1; }; . "$0"; env_set C 1' "$REPO/deploy/env.sh" 2>&1)"; code=$?
check "nor does half of it" '[ $code -ne 0 ] && cmp -s "$WORK/kept" "$WORK/kept.was"'

# --- an image from another machine --------------------------------------------------------------

# What is published, the fast machine's checkout and the server's.
PUBLISHED="$WORK/published.git" FAST="$WORK/fast" SLOW="$WORK/slow" DRIVE="$WORK/drive"
export GIT_CONFIG_GLOBAL="$WORK/gitconfig" GIT_CONFIG_NOSYSTEM=1
git config --global user.name Test; git config --global user.email test@example.com; git config --global init.defaultBranch main
git init -q --bare "$PUBLISHED"; git clone -q "$PUBLISHED" "$FAST" 2>/dev/null
mkdir -p "$FAST/crates/deploy" "$DRIVE"
cp "$HERE/../deploy/purrlor" "$HERE/../deploy/push.sh" "$HERE/../deploy/update-from-share.sh" "$HERE/../deploy/compose.yml" "$HERE/../deploy/Dockerfile" "$HERE/../deploy/env.sh" "$HERE"/../deploy/terms.* "$FAST/crates/deploy/"
printf 'deploy/.push-to\n' > "$FAST/crates/.gitignore"
commit() { echo "$1" > "$FAST/crates/note"; git -C "$FAST" add -A; git -C "$FAST" commit -qm "$1"; }
publish() { git -C "$FAST" push -q origin main 2>/dev/null; }
push_it() { out="$("$FAST/crates/deploy/push.sh" "$@" 2>&1 </dev/null)"; }
commit one; publish; git clone -q "$PUBLISHED" "$SLOW"
printf 'PURRLOR_DOMAIN=chat.example\nCOMPOSE_PROJECT_NAME=purrlor\n' > "$WORK/env5"
slow() { reset_log; out="$(PURRLOR_ENV_FILE="$WORK/env5" "$SLOW/crates/deploy/purrlor" "$@" 2>&1 </dev/null)"; }
head_of() { git -C "$1" rev-parse HEAD; }

push_it; code=$?; check "push.sh wants a folder" '[ $code -ne 0 ] && grep -q "Say which folder" <<<"$out"'
slow update --from "$DRIVE"; code=$?; check "nothing there yet" '[ $code -ne 0 ] && grep -q "no image in" <<<"$out" && ! grep -q IMAGES "$WORK/env5"'
commit two
push_it "$DRIVE/images"; code=$?; check "what isn't pushed isn't built" '[ $code -ne 0 ] && grep -q "git push" <<<"$out" && [ ! -e "$DRIVE/images/image.txt" ]'
publish; echo changed > "$FAST/crates/note"
push_it "$DRIVE/images"; code=$?; check "nor what isn't committed" '[ $code -ne 0 ] && grep -q "Commit them first" <<<"$out"'
git -C "$FAST" checkout -q -- .
reset_log; push_it "$DRIVE/images"; code=$?
check "an image on the drive" '[ $code -eq 0 ] && grep -qx "commit=$(head_of "$FAST")" "$DRIVE/images/image.txt" && [ -z "$(ls -A "$DRIVE/images" | grep part)" ]'
commit three; publish
slow update --check --from "$DRIVE/images"
slow update --from "$DRIVE/images"; code=$?
check "the server starts it and builds nothing" '[ $code -eq 0 ] && grep -q "docker tag purrlor-server:pushed purrlor-purrlor:latest" "$LOG" && grep -q "compose .* up -d" "$LOG" && ! grep -q " build" "$LOG"'
check "and brings what streams need, switched off" '[ "$(grep -cx "COMPOSE_PROFILES=streams\|PURRLOR_STREAMS_START=off\|PURRLOR_STREAMS=rtmp://chat.example/live\|PURRLOR_RTMP_PORT=1935" "$WORK/env5")" = 4 ] && grep -q "under Server admin" <<<"$out"'
check "and terms to write one's own in" '[ -f "$SLOW/crates/deploy/custom/terms.html" ] && grep -q "still the sample" <<<"$out"'
echo "<main>slow terms</main>" > "$SLOW/crates/deploy/custom/terms.html"
check "with the code it was made from, and not what came after" '[ "$(head_of "$SLOW")" = "$(sed -n s/^commit=//p "$DRIVE/images/image.txt")" ] && [ "$(head_of "$SLOW")" != "$(head_of "$FAST")" ]'
slow update --check; code=$?; check "nothing newer on the drive" '[ $code -eq 0 ] && grep -q "Up to date" <<<"$out"'
sed -i "s/^COMPOSE_PROFILES=.*/COMPOSE_PROFILES=https,calls/" "$WORK/env5"; secret="$(grep MEDIAMTX_SECRET "$WORK/env5")"
slow update; code=$?; check "beside the other parts, with the secret there is" 'grep -qx COMPOSE_PROFILES=https,calls,streams "$WORK/env5" && grep -qx "$secret" "$WORK/env5"'
slow update; code=$?; check "again: only what the settings changed" '[ $code -eq 0 ] && ! grep -q "docker load" "$LOG" && grep -q "up -d" "$LOG"'
push_it; slow update --check; code=$?; check "it remembers the folder, both do" '[ $code -eq 10 ] && grep -q "An update is waiting" <<<"$out"'
truncate -s 20 "$DRIVE/images/purrlor-server-$(head_of "$FAST" | cut -c1-12).tar.gz"
slow update; code=$?; check "half a file is never loaded" '[ $code -ne 0 ] && grep -q "Nothing was changed" <<<"$out" && ! grep -q "docker load\|up -d" "$LOG"'
push_it; slow update; code=$?; check "and then a whole one" '[ $code -eq 0 ] && grep -qx "$(head_of "$FAST")" "$WORK/label"'
sed -i "s/^commit=.*/commit=$(git -C "$FAST" rev-parse HEAD~1)/" "$DRIVE/images/image.txt"
slow update; code=$?; check "never back to an older one" '[ $code -ne 0 ] && grep -q "older than what runs here" <<<"$out" && ! grep -q "docker load" "$LOG"'
sed -i "s/^commit=.*/commit=$(printf 'f%.0s' $(seq 40))/" "$DRIVE/images/image.txt"
slow update; code=$?; check "nor one of code that nobody has" '[ $code -ne 0 ] && grep -q "Push that branch first" <<<"$out"'
push_it; sed -i "s#^platform=.*#platform=linux/riscv64#" "$DRIVE/images/image.txt"; rm "$WORK/label"
slow update; code=$?; check "nor one for another kind of machine" '[ $code -ne 0 ] && grep -q "PURRLOR_PLATFORM" <<<"$out"'
mv "$DRIVE" "$DRIVE.away"
slow update; code=$?; check "the drive isn't connected" '[ $code -ne 0 ] && grep -q "Is the drive connected" <<<"$out" && ! grep -q "up -d" "$LOG"'
slow update --build; code=$?; check "building here again" '[ $code -eq 0 ] && grep -q "compose .* build" "$LOG"'

# The script that push.sh leaves beside the image.
sed -i '/^PURRLOR_IMAGES=/d' "$WORK/env5"
shared() { reset_log; out="$(PURRLOR_ENV_FILE="$SLOW/crates/deploy/.env" bash "$DRIVE/images/update-from-share.sh" "$@" 2>&1 </dev/null)"; }
mv "$DRIVE.away" "$DRIVE"; commit four; publish; push_it; BEFORE="$(head_of "$SLOW")"
shared "$WORK/nowhere"; code=$?; check "the script: no server in that folder" '[ $code -ne 0 ] && grep -q "isn.t a clone" <<<"$out"'
shared "$SLOW"; code=$?; check "nor one that isn't set up" '[ $code -ne 0 ] && grep -q "setup.sh" <<<"$out" && [ ! -e "$SLOW/images" ]'
cp "$WORK/env5" "$SLOW/crates/deploy/.env"
FILE="purrlor-server-$(head_of "$FAST" | cut -c1-12).tar.gz"
cp "$DRIVE/images/$FILE" "$WORK/whole"; truncate -s 20 "$DRIVE/images/$FILE"
shared "$SLOW"; code=$?; check "half an image isn't taken" '[ $code -ne 0 ] && grep -q "Nothing was changed" <<<"$out" && [ -z "$(ls -A "$SLOW/images")" ] && [ "$(head_of "$SLOW")" = "$BEFORE" ] && [ ! -s "$LOG" ]'
cp "$WORK/whole" "$DRIVE/images/$FILE"
shared "$SLOW"; code=$?
check "a whole one is, and the server starts it" '[ $code -eq 0 ] && cmp -s "$WORK/whole" "$SLOW/images/$FILE" && [ "$(head_of "$SLOW")" = "$(head_of "$FAST")" ] && grep -q "docker load" "$LOG" && grep -q "up -d" "$LOG" && ! grep -q " build" "$LOG"'
shared "$SLOW"; code=$?; check "again: nothing new to load" '[ $code -eq 0 ] && ! grep -q "docker load" "$LOG"'
# Even where the older ones look newer, or as old: some systems tell files apart by the second only.
for word in five six; do touch -t 203001010000 "$DRIVE"/images/purrlor-server-* "$SLOW"/images/purrlor-server-*; commit "$word"; publish; push_it; shared "$SLOW"; done
check "two images are kept, and the new one always" '[ "$(find "$SLOW/images" -name "purrlor-server-*" | wc -l)" -eq 2 ] && [ -f "$SLOW/images/purrlor-server-$(head_of "$FAST" | cut -c1-12).tar.gz" ]'

# Releases, or every change on master, with images that are published.
mkdir -p "$WORK/registry"
ready() { git -C "$FAST" rev-parse "$1^{commit}" > "$WORK/registry/sha-$(git -C "$FAST" rev-parse "$1^{commit}")"; }
on_master() { git -C "$FAST" push -q --tags origin main main:master 2>/dev/null; }
release() {
  case "$1" in *-*) ;; *) echo "${1#v}" > "$FAST/VERSION"; git -C "$FAST" add VERSION; git -C "$FAST" commit -q --amend --no-edit ;; esac
  git -C "$FAST" tag -a "$1" -m "$1"
}
setting() { grep -qx "$1=$2" "$WORK/env5"; }
settled() { slow update --check && grep -q "Up to date" <<<"$out"; }
slow channel; check "it says what it follows" 'grep -q "the branch it was cloned with: main" <<<"$out"'
on_master; slow update --stable; code=$?; check "no release yet" '[ $code -ne 0 ] && grep -q "no release" <<<"$out" && ! setting PURRLOR_CHANNEL stable'
git -C "$FAST" tag v1.9.0 "$(git -C "$FAST" commit-tree -m old "$(git -C "$FAST" hash-object -t tree /dev/null -w)")"; on_master
slow update --stable; code=$?; check "nor are those of the Purrlor before this one" '[ $code -ne 0 ] && grep -q "no release" <<<"$out"'
commit seven; release v2.0.0; on_master; cp "$WORK/env5" "$WORK/env5.before"; BEFORE="$(head_of "$SLOW")"
slow update --check --stable; code=$?; check "one whose image isn't there yet" '[ $code -eq 0 ] && grep -q "on its way: Purrlor 2.0.0" <<<"$out"'
slow update --stable; code=$?; check "changes nothing" '[ $code -ne 0 ] && grep -q "Nothing was changed" <<<"$out" && cmp -s "$WORK/env5" "$WORK/env5.before" && [ "$(head_of "$SLOW")" = "$BEFORE" ] && ! grep -q "up -d\|docker tag" "$LOG"'
ready v2.0.0; commit eight; ready HEAD; on_master
slow update --check --stable; code=$?; check "only looking changes no settings" '[ $code -eq 10 ] && cmp -s "$WORK/env5" "$WORK/env5.before"'
slow update --stable; code=$?
check "the release, downloaded and not built" '[ $code -eq 0 ] && setting PURRLOR_CHANNEL stable && [ "$(head_of "$SLOW")" = "$(git -C "$FAST" rev-parse "v2.0.0^{commit}")" ] && grep -qx "$(head_of "$SLOW")" "$WORK/label" && grep -q "up -d" "$LOG" && ! grep -q " build" "$LOG" && [ "$(grep -c "docker pull" "$LOG")" -eq 1 ] && [ -z "$(ls -A "$WORK/pulled")" ]'
check "and not what came after" 'settled'
slow update; code=$?; check "again: nothing to download" '[ $code -eq 0 ] && ! grep -q "docker pull\|docker tag ghcr" "$LOG"'
slow channel; check "it says so" 'grep -q "Purrlor 2.0.0" <<<"$out" && grep -q "the releases" <<<"$out" && grep -q "downloaded" <<<"$out"'
slow update --edge; code=$?; check "every change" '[ $code -eq 0 ] && setting PURRLOR_CHANNEL edge && [ "$(head_of "$SLOW")" = "$(head_of "$FAST")" ] && grep -qx "$(head_of "$FAST")" "$WORK/label"'
slow update --stable; code=$?; check "back to releases, but never to an older one" '[ $code -eq 0 ] && grep -q "newer than the newest release (2.0.0)" <<<"$out" && setting PURRLOR_CHANNEL stable && [ "$(head_of "$SLOW")" = "$(head_of "$FAST")" ]'
commit nine; release v2.0.1; release v2.0.0-rc9; ready HEAD; on_master
slow update --check; code=$?; check "until the next one" '[ $code -eq 10 ]'
slow update; code=$?; check "which it takes" '[ $code -eq 0 ] && [ "$(head_of "$SLOW")" = "$(git -C "$FAST" rev-parse "v2.0.1^{commit}")" ] && grep -q "Downloading Purrlor 2.0.1" <<<"$out"'
slow channel edge; commit ten; on_master; echo wrong > "$WORK/registry/sha-$(head_of "$FAST")"; BEFORE="$(head_of "$SLOW")"
slow update; code=$?; check "an image that isn't what its name says" '[ $code -ne 0 ] && grep -q "Nothing was changed" <<<"$out" && [ "$(head_of "$SLOW")" = "$BEFORE" ] && ! grep -q "docker tag" "$LOG"'
slow update --build; code=$?; check "or built here, on the same channel" '[ $code -eq 0 ] && setting PURRLOR_CHANNEL edge && setting PURRLOR_IMAGES build && grep -q "compose .* build" "$LOG" && [ "$(head_of "$SLOW")" = "$(head_of "$FAST")" ]'
slow update --stable --from "$DRIVE/images"; code=$?; check "not two places at once" '[ $code -ne 0 ] && grep -q Usage <<<"$out"'
ready HEAD; commit eleven; publish; git -C "$SLOW" -c advice.detachedHead=false checkout -q --detach HEAD~1; push_it; on_master; rm -f "$WORK/label"
slow update --from "$DRIVE/images"; code=$?; check "from the drive again" '[ $code -eq 0 ] && setting PURRLOR_CHANNEL "" && [ "$(head_of "$SLOW")" = "$(head_of "$FAST")" ] && grep -q "docker load" "$LOG"'

# When an update isn't all well.
at() { [ "$(head_of "$SLOW")" = "$(git -C "$FAST" rev-parse "$1^{commit}")" ]; }
runs() { [ "$(cat "$WORK/running")" = "$(git -C "$FAST" rev-parse "$1^{commit}")" ]; }
change_database() { mkdir -p "$FAST/crates/server/migrations"; echo "$2" > "$FAST/crates/server/migrations/$1.sql"; }
change_database 0001_first one; commit one-more; ready HEAD; on_master
slow update --edge; check "nothing is kept of a version that was followed by one that answers" 'at HEAD && runs HEAD && [ ! -e "$WORK/before" ]'
commit built-here; on_master
slow update --build; check "an image built here says what it is of" '[ "$(cat "$WORK/label")" = "$(head_of "$FAST")" ]'
slow update --edge; code=$?; check "so a channel takes it, published or not" '[ $code -eq 0 ] && ! grep -q "docker pull\| build" "$LOG" && setting PURRLOR_IMAGES ""'
: > "$WORK/label"; cp "$WORK/label" "$WORK/running"
slow update --stable; code=$?; check "one from before they said so stays too, and the channel is kept" '[ $code -eq 0 ] && grep -q "already stays" <<<"$out" && setting PURRLOR_CHANNEL stable && ! grep -q " build\|docker tag ghcr" "$LOG" && grep -q "up -d" "$LOG"'
rm "$WORK/label"; slow update; code=$?; check "but not if there is none at all" '[ $code -ne 0 ] && grep -q "update --build" <<<"$out"'
git -C "$SLOW" rev-parse HEAD~1 > "$WORK/label"
slow update --check; code=$?; check "an update that stopped halfway isn't up to date" '[ $code -eq 10 ] && grep -q "stopped halfway" <<<"$out"'
ready HEAD; slow update; code=$?; check "and is finished" '[ $code -eq 0 ] && runs HEAD && slow update --check'
slow channel edge; commit broken; ready HEAD; on_master; head_of "$FAST" > "$WORK/broken"
slow update; code=$?; check "one that doesn't answer: how to go back" '[ $code -ne 0 ] && grep -q "update --back" <<<"$out" && [ "$(cat "$WORK/before")" = "$(git -C "$FAST" rev-parse HEAD~1)" ] && ! grep -q "image prune" "$LOG"'
slow update; check "trying again doesn't forget the one that did" '[ "$(cat "$WORK/before")" = "$(git -C "$FAST" rev-parse HEAD~1)" ]'
MIGRATED=2 slow update --back; code=$?; check "not back to one that can't read the database any more" '[ $code -ne 0 ] && grep -q "isn.t possible" <<<"$out" && grep -q "Nothing is lost" <<<"$out" && at HEAD && ! grep -q "up -d --remove" "$LOG"'
MIGRATED=1 slow update --back; code=$?; check "back" '[ $code -eq 0 ] && at HEAD~1 && runs HEAD~1 && [ ! -e "$WORK/before" ]'
slow update --back; code=$?; check "and no further" '[ $code -ne 0 ] && grep -q "nothing to go back to" <<<"$out"'
slow update --check; code=$?; check "the newest is offered again" '[ $code -eq 10 ]'
commit mended; ready HEAD; on_master; slow update; code=$?; check "until one mends it" '[ $code -eq 0 ] && runs HEAD'
commit unbuildable; on_master; BUILD_FAILS=1 slow update --build; code=$?; check "a build that fails stops nothing" '[ $code -ne 0 ] && grep -q "goes on running" <<<"$out" && ! grep -q "up -d" "$LOG" && runs HEAD~1'
MIGRATED=1 slow update --back; code=$?; check "and can be gone back from" '[ $code -eq 0 ] && at HEAD~1 && runs HEAD~1'
ready HEAD; slow update --edge

# Tags that are moved, taken back or wrong, and a history that was written anew.
commit next; release v2.2.0; ready HEAD; on_master; slow update --check --stable
check "a release is offered" 'grep -q "on v2.2.0" <<<"$out"'
git -C "$FAST" push -q origin :refs/tags/v2.2.0; git -C "$FAST" tag -d v2.2.0 >/dev/null
slow update --check --stable; code=$?; check "and not once it was taken back" '[ $code -eq 0 ] && grep -q "newest release (2.0.1)" <<<"$out" && [ -z "$(git -C "$SLOW" tag -l v2.2.0)" ]'
git -C "$FAST" tag v9.9.9; on_master
slow update --check --stable; code=$?; check "nor a tag that VERSION doesn't know" '[ $code -eq 0 ] && grep -q "newest release (2.0.1)" <<<"$out"'
git -C "$FAST" push -q origin :refs/tags/v9.9.9; git -C "$FAST" tag -d v9.9.9 >/dev/null
slow update; git -C "$FAST" reset -q --hard HEAD~1; commit anew; ready HEAD; git -C "$FAST" push -q -f origin main:master
slow update; code=$?; check "a history written anew: what to do" '[ $code -ne 0 ] && grep -q "reset --keep origin/master" <<<"$out"'
git -C "$SLOW" reset -q --keep origin/master; slow update; code=$?; check "which works" '[ $code -eq 0 ] && runs HEAD'
change_database 0002_second two; commit changes; ready HEAD; git -C "$FAST" push -q origin main:master; slow update
git -C "$FAST" reset -q --hard HEAD~1; change_database 0002_second other; commit otherwise; ready HEAD; git -C "$FAST" push -q -f origin main:master
slow update; code=$?; check "unless the database has moved on" '[ $code -ne 0 ] && grep -q "changed the database" <<<"$out" && ! grep -q "reset --keep" <<<"$out"'
git -C "$SLOW" reset -q --hard origin/master; slow update

# A backup of a newer version.
mkdir -p "$VOLS/purrlor_keys" "$VOLS/purrlor_media"
slow backup "$WORK/of-new"; NEWER="$(ls "$WORK"/of-new/*.tar.gz)"
check "a backup says which version can read it" 'tar -xzOf "$NEWER" ./MANIFEST | grep -qx "commit $(head_of "$FAST")"'
git -C "$SLOW" reset -q --hard HEAD~1; head_of "$SLOW" > "$WORK/label"
slow restore "$NEWER" --yes; code=$?
check "one that can't read it refuses before it touches anything" '[ $code -ne 0 ] && grep -q "needs Purrlor" <<<"$out" && grep -q "update --edge" <<<"$out" && ! grep -q "drop schema\| stop\|pg_dump" "$LOG"'
slow update; slow restore "$NEWER" --yes; code=$?; check "after the update it goes" '[ $code -eq 0 ] && grep -q "drop schema" "$LOG"'
commit same-database; ready HEAD; on_master; slow update; rm -r "$WORK/of-new"; slow backup "$WORK/of-new"; NEWER="$(ls "$WORK"/of-new/*.tar.gz)"
git -C "$SLOW" reset -q --hard HEAD~1; head_of "$SLOW" > "$WORK/label"
slow restore "$NEWER" --yes; code=$?; check "nor is it needed if nothing was done to the database since" '[ $code -eq 0 ]'
mkdir "$WORK/undated" && tar -xzf "$NEWER" -C "$WORK/undated" && sed -i /^commit/d "$WORK/undated/MANIFEST" && (cd "$WORK/undated" && rm SHA256SUMS && sha256sum -- * > SHA256SUMS) && tar -czf "$WORK/undated.tar.gz" -C "$WORK/undated" .
slow restore "$WORK/undated.tar.gz" --yes; code=$?; check "one from before they said so: with a warning" '[ $code -eq 0 ] && grep -q "can.t be told" <<<"$out"'
head_of "$SLOW" > "$WORK/broken"
slow restore "$NEWER" --yes; code=$?; check "if it doesn't answer then, how to go back" '[ $code -ne 0 ] && grep -q "Go back to how things were with: .*before-restore" <<<"$out"'
rm "$WORK/broken"; slow update

# An image that came along and isn't taken doesn't stay.
commit dirty; ready HEAD; on_master; echo changed >> "$SLOW/crates/note"
slow update; code=$?; check "changed here: nothing moves, and the image goes again" '[ $code -ne 0 ] && grep -q "local changes" <<<"$out" && [ -z "$(ls -A "$WORK/pulled")" ]'
git -C "$SLOW" checkout -q -- .; slow update
git -C "$FAST" push -q -f origin main
slow update --from "$DRIVE/images" --stable; code=$?; check "not two places at once, whichever comes first" '[ $code -ne 0 ] && grep -q Usage <<<"$out"'

# A new server, from a clone.
NEW="$WORK/new"; cp "$HERE/../deploy/setup.sh" "$FAST/crates/deploy/"; commit twelve; release v2.1.0; ready HEAD; commit thirteen; ready HEAD; on_master
new_one() {
  rm -rf "${NEW:?}" "${BIN:?}/purrlor" "$WORK/env6" "$WORK/label" "$WORK/running" "$WORK/before"; git clone -q -b "${1:-master}" "$PUBLISHED" "$NEW" 2>/dev/null; reset_log
  out="$(env PURRLOR_ENV_FILE="$WORK/env6" SETUP_DOMAIN=new.example SETUP_HTTPS=front SETUP_CALLS=no SETUP_STREAMS=no SETUP_RELAY=none SETUP_ADMIN=luna \
    SETUP_ADMIN_PASSWORD=password1 SETUP_BACKUPS=no SETUP_FIREWALL=no "${@:2}" bash "$NEW/crates/deploy/setup.sh" 2>&1 </dev/null)"
}
new_one master A=1; code=$?; check "a new server takes the newest release" '[ $code -eq 0 ] && grep -qx PURRLOR_CHANNEL=stable "$WORK/env6" && [ "$(git -C "$NEW" describe)" = v2.1.0 ] && ! grep -q " build" "$LOG" && grep -qx "$(head_of "$NEW")" "$WORK/label"'
new_one master SETUP_CHANNEL=edge; code=$?; check "or the newest" '[ $code -eq 0 ] && grep -qx PURRLOR_CHANNEL=edge "$WORK/env6" && [ "$(head_of "$NEW")" = "$(head_of "$FAST")" ] && ! grep -q " build" "$LOG"'
rm "$WORK/registry/sha-$(head_of "$FAST")"
new_one master SETUP_CHANNEL=edge; code=$?; check "built, if its image isn't there yet" '[ $code -eq 0 ] && grep -q "Building it on this machine instead" <<<"$out" && grep -q "compose .* build" "$LOG"'
new_one main A=1; code=$?; check "another branch is built, and nothing is asked" '[ $code -eq 0 ] && ! grep -q PURRLOR_CHANNEL "$WORK/env6" && grep -q "compose .* build" "$LOG"'
new_one master SETUP_CHANNEL=build; code=$?; check "or master, if that is what one wants" '[ $code -eq 0 ] && ! grep -q PURRLOR_CHANNEL "$WORK/env6" && grep -q "compose .* build" "$LOG"'

check "no update touched the terms" 'grep -q "slow terms" "$SLOW/crates/deploy/custom/terms.html"'

# --- the terms of the Purrlor before this one -----------------------------------------------------

# bring FILE -> as import.sh does it with the terms in a backup, by the plainest sh there is.
bring() { out="$(cd "$REPO/deploy" && umask 077 && sh -euc 'DIR=$PWD; . "$DIR/terms.sh"; terms_bring "$1"' sh "$1" 2>&1)"; }
rm -r "${REPO:?}/deploy/custom"
bring "$WORK/none.html"; code=$?
check "none came: the sample, and it says so" '[ $code -eq 0 ] && cmp -s "$TERMS" "$REPO/deploy/terms.html" && grep -q "still the sample" <<<"$out"'
bring "$HERE/../../apps/web/public/terms.html"; code=$?
check "its sample isn't taken for terms" '[ $code -eq 0 ] && cmp -s "$TERMS" "$REPO/deploy/terms.html"'
echo "<main>old terms v1</main>" > "$WORK/old.html"
bring "$WORK/old.html"; code=$?
check "its own terms come along, and it says to read them again" '[ $code -eq 0 ] && cmp -s "$TERMS" "$WORK/old.html" && [ "$(stat -c %a "$TERMS")" = 644 ] && grep -q "Read them again" <<<"$out"'
echo "<main>old terms v2</main>" > "$WORK/old.html"
bring "$WORK/old.html"
check "newer ones too, with the next import" 'grep -q "old terms v2" "$TERMS"'
echo "<main>new terms</main>" > "$TERMS"; echo "<main>old terms v3</main>" > "$WORK/old.html"
bring "$WORK/old.html"; code=$?
check "but never over what was written here" '[ $code -eq 0 ] && grep -q "new terms" "$TERMS" && grep -q "stay behind" <<<"$out"'
touch "$WORK/taken"
(export PURRLOR_CUSTOM_DIR="$WORK/taken"; bring "$WORK/old.html"; code=$?; [ $code -ne 0 ]); said=$?
check "where they can't be put, it says so, and the import is done all the same" '[ $said -eq 0 ] && grep -A1 "^terms_bring" "$HERE/../deploy/import.sh" | grep -q "||"'
check "the folder is made before Docker makes it, which would be root's" '[ "$(grep -n "mkdir -p \"\$CUSTOM_DIR\"" "$HERE/../deploy/import.sh" | cut -d: -f1)" -lt "$(grep -n "^compose create" "$HERE/../deploy/import.sh" | head -1 | cut -d: -f1)" ]'
check "import.sh does this" 'grep -q "^terms_bring \"\$work/terms.html\"" "$HERE/../deploy/import.sh"'

# --- and its settings ----------------------------------------------------------------------------

mkdir -p "$WORK/came"
printf '%s\n' MATRIX_MAX_UPLOAD_BYTES=104857600 'WATCH_MAX_VIDEOS="50"' STREAM_MAX_HOURS=1.5 STREAM_MAX_LIVE=5000 STREAM_REPLAY_HOURS=often MATRIX_URL_PREVIEWS=[] OUTBOUND_PROXY=http://me:hush3@proxy.example:3128 DOH_SERVER=x PURRLOR_INSTANCE_NAME= PURRLOR_METRICS_TOKEN=hush MATRIX_BOT_PASSWORD=hush2 MATRIX_ALLOW_REGISTRATION=true > "$WORK/came/env"
echo PURRLOR_DOMAIN=x.example > "$WORK/came/.env"
sed -n -e '/^set_env() {/,/^env_here() {/p' -e '/^env_there() {/p' -e '/^say "Settings"/,/^say "Terms/p' "$HERE/../deploy/import.sh" | grep -v '^say ' > "$WORK/came/settings.sh"
out="$(cd "$WORK/came" && work=$WORK/came sh -eu settings.sh 2>&1)"; code=$?
check "what was set there is taken" '[ $code -eq 0 ] && grep -qx PURRLOR_UPLOAD_LIMIT=100 "$WORK/came/.env"'
came() { grep -qxF "$1" "$WORK/came/.env"; }
check "numbers that the server wouldn't start with are made to fit, or left" 'came PURRLOR_VIDEOS_MOST=50 && came PURRLOR_STREAM_HOURS=2 && came PURRLOR_STREAMS_MOST=100 && ! grep -q REPLAY_HOURS "$WORK/came/.env"'
check "no previews stay none, and the proxy stays" 'came PURRLOR_LINK_PREVIEWS=off && came PURRLOR_PROXY=http://me:hush3@proxy.example:3128 && ! grep -q "_PROXY is set there\|PREVIEWS is set there" <<<"$out"'
check "or at least named, and no secret is said" 'grep -q "DOH_SERVER is set there. Nothing" <<<"$out" && grep -q "METRICS_TOKEN is set" <<<"$out" && grep -q "ALLOW_REGISTRATION is set there. What" <<<"$out" && ! grep -q "hush\|INSTANCE_NAME\|BOT" <<<"$out"'

# --- people --------------------------------------------------------------------------------------

export SERVER_UP=1
reset_log
run user reset-password --help; code=$?
check "an option isn't a name" '[ $code -ne 0 ] && ! grep -q "purrlor-server" "$LOG"'
run user deactivate pepper; code=$?
check "deactivating asks first" '[ $code -ne 0 ] && ! grep -q "purrlor-server" "$LOG"'
run user deactivate pepper --yes --reason "asked to"
check "then does it, with the reason" 'grep -q "purrlor-server deactivate pepper --reason asked to" "$LOG"'
run pages hide pepper --yes; code=$?
check "hiding needs a reason" '[ $code -ne 0 ] && ! grep -q "pages hide" "$LOG"'
run pages hide pepper --reason spam --yes
check "and passes it on" 'grep -q "purrlor-server pages hide pepper --reason spam" "$LOG"'
run pages off pepper --yes; code=$?; check "so does keeping only the page from visitors" '[ $code -ne 0 ] && ! grep -q "pages off" "$LOG"'
run pages off pepper --reason spam --yes; run pages on pepper
check "and back" 'grep -q "purrlor-server pages off pepper --reason spam" "$LOG" && grep -q "purrlor-server pages on pepper" "$LOG"'
out="$(printf 'long enough\n' | "$REPO/deploy/purrlor" user add mochi --admin 2>&1)"
check "a new account's password goes in on standard input" 'grep -q "purrlor-server account mochi admin" "$LOG" && [ "$(cat "$VOLS/typed")" = "long enough" ] && ! grep -q "long enough" "$LOG"'
out="$(printf 'short\n' | "$REPO/deploy/purrlor" user add mochi 2>&1)"; code=$?
check "a short one is refused" '[ $code -ne 0 ]'
run signup-code new
check "a sign-up code" 'grep -q "purrlor-server signups code new" "$LOG"'
run signup-email maybe; code=$?
check "on or off and nothing else" '[ $code -ne 0 ] && ! grep -q "signups email" "$LOG"'
run user email pepper pepper@cats.example
check "an address is changed" 'grep -q "purrlor-server email pepper pepper@cats.example" "$LOG"'

# --- errors, streams and files -------------------------------------------------------------------

run errors web
check "errors" 'grep -q "purrlor-server errors web" "$LOG"'
run errors everything; code=$?
check "but only what there is" '[ $code -ne 0 ]'
run metrics prometheus
check "numbers" 'grep -q "purrlor-server metrics prometheus" "$LOG"'
stream=0193e5a0-0000-7000-8000-000000000001
run streams delete "$stream"; code=$?
check "deleting a replay asks first" '[ $code -ne 0 ] && ! grep -q "streams delete" "$LOG"'
run streams delete --yes ../x; code=$?
check "and only a stream's ID is one" '[ $code -ne 0 ] && ! grep -q "streams delete" "$LOG"'
run streams end "$stream" --reason loud
check "ending one" 'grep -q "purrlor-server streams end $stream --reason loud" "$LOG"'
run streams export "$stream" "$WORK/saved"; code=$?
check "a replay is saved, and only its files" '[ $code -eq 0 ] && [ "$(ls "$WORK/saved" | tr "\n" " ")" = "$stream-1.mp4 $stream-2.mp4 $stream-chat.jsonl " ] && ! grep -q "cp purrlor:.*passwd" "$LOG"'
run takedown file https://chat.example/media/x; code=$?
check "taking down needs a reason" '[ $code -ne 0 ] && ! grep -q "takedown file" "$LOG"'
run takedown album pepper "My art" --reason stolen
check "an album" 'grep -q "purrlor-server takedown album pepper My art --reason stolen" "$LOG"'
run takedown run; code=$?
check "deleting for good asks first" '[ $code -ne 0 ] && ! grep -q "takedown run" "$LOG"'

run alerts check
ERRORS=9 WEB_ERRORS=3 run alerts check
check "many errors are told" 'grep -q "the server had many errors" <<<"$out" && ! grep -q "browsers" <<<"$out"'
run alerts check
check "and that they stopped" 'grep -q "Fine again" <<<"$out"'
echo 2 > "$WORK/restarts"; run alerts check
check "one that crashed, though it runs again" 'grep -q "purrlor crashed and was started again" <<<"$out"'
run alerts check; check "once" '! grep -q "crashed" <<<"$out"'
touch -d "@$(($(date +%s) - 1200))" "$WORK"/state/crashed-*; run alerts check; check "and no longer than that" 'grep -q "Fine again" <<<"$out"'; rm "$WORK/restarts"
touch "$WORK/state/paused"; CURL_FAILS=1 PURRLOR_ALERT_WAIT=0 run alerts check
check "nothing while it is stopped on purpose" '! grep -q "answering" <<<"$out"'
touch -d "@$(($(date +%s) - 10800))" "$WORK/state/paused"; CURL_FAILS=1 PURRLOR_ALERT_WAIT=0 run alerts check
check "unless that never ended" 'grep -q "the server isn.t answering" <<<"$out"'
rm "$WORK/state/paused"; run alerts check

MEDIA="$VOLS/$(sed -n 's/^COMPOSE_PROJECT_NAME=//p' "$PURRLOR_ENV_FILE")_media"
mkdir -p "$MEDIA/ab" "$MEDIA/tmp"; echo meow > "$MEDIA/ab/one"; echo purr > "$MEDIA/ab/two"; echo half > "$MEDIA/tmp/part"
mkdir "$WORK/full" && touch "$WORK/full/x"
for bad in relative "$WORK/a b" "$WORK/../x" / "$WORK/full" "$WORK/no/such"; do
  run media move "$bad" --yes; code=$?
  check "uploads aren't moved to '$bad'" '[ $code -ne 0 ] && ! grep -q "stop purrlor" "$LOG" && [ -z "$(sed -n "s/^PURRLOR_MEDIA_DIR=//p" "$PURRLOR_ENV_FILE")" ]'
done
run media move "$WORK/disk"; code=$?
check "moving asks first" '[ $code -ne 0 ] && ! grep -q "stop purrlor" "$LOG" && [ ! -e "$WORK/disk" ]'
COPY_FAILS=1 run media move "$WORK/disk" --yes; code=$?
check "a copy that fails changes nothing" '[ $code -ne 0 ] && grep -q "start purrlor" "$LOG" && ! grep -q "up -d purrlor" "$LOG" && [ -z "$(sed -n "s/^PURRLOR_MEDIA_DIR=//p" "$PURRLOR_ENV_FILE")" ]'
rm -rf "${WORK:?}/disk"
run media move "$WORK/disk" --yes; code=$?
check "uploads move to a folder" '[ $code -eq 0 ] && env_is PURRLOR_MEDIA_DIR "$WORK/disk" && [ "$(cat "$WORK/disk/ab/one")" = meow ] && [ ! -e "$WORK/disk/tmp/part" ]'
check "the old copy stays until it is deleted" '[ -f "$MEDIA/ab/one" ]'
run media move default --yes; code=$?
check "and is in the way of moving back" '[ $code -ne 0 ] && grep -q "media clean" <<<"$out"'
run media clean --yes
check "then it is gone, and the new one isn't" '[ ! -e "$MEDIA/ab" ] && [ -f "$WORK/disk/ab/one" ]'
echo new > "$WORK/disk/ab/three"
run backup "$WORK/after-move"; code=$?
check "a backup has what is in the folder" '[ $code -eq 0 ] && tar -xzOf "$WORK"/after-move/*.tar.gz ./media.tar | tar -t | grep -q ab/three'
run media move default --yes; code=$?
check "and back again" '[ $code -eq 0 ] && env_is PURRLOR_MEDIA_DIR "" && [ -f "$MEDIA/ab/three" ]'

run open-signups
check "sign-ups open" 'env_is PURRLOR_SIGN_UP on'
if [ "$(id -u)" -ne 0 ]; then
  out="$(PURRLOR_NO_ROOT='' "$REPO/deploy/purrlor" backup 2>&1)"; code=$?
  check "needs root" '[ $code -ne 0 ] && grep -q sudo <<<"$out"'
fi
run nonsense; code=$?
check "an unknown command" '[ $code -ne 0 ]'

echo "$passes passed, $fails failed"
[ "$fails" -eq 0 ]
