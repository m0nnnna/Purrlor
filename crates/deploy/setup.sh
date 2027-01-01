#!/usr/bin/env bash
# Guided setup of a server of the rebuild, safe to run again: docs/server.md.
#
#   sudo bash crates/deploy/setup.sh
#
# It checks the machine, installs Docker if it's missing, asks a few things, writes .env with new secrets, gets and
# starts the server (with Caddy for HTTPS unless something in front does that), makes the first admin and installs the
# `purrlor` command. It lives beside the Purrlor before this one without touching it: another compose project
# (purrlor-next), other ports, and `purrlor-next` for the command.
#
# Every question can be answered in the environment instead, which is how dev/deploy.test.sh runs it:
#   SETUP_DOMAIN  SETUP_HTTPS (here|front)  SETUP_BIND  SETUP_CALLS SETUP_STREAMS (yes|no)  SETUP_CALLS_DOMAIN  SETUP_IP
#   SETUP_CHANNEL (stable|edge|build)  SETUP_RELAY (a server's name|none|own)  SETUP_SIGN_UP (on|off)  SETUP_ADMIN  SETUP_ADMIN_PASSWORD  SETUP_BACKUPS SETUP_FIREWALL (yes|no)
set -euo pipefail

DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
ENV_FILE="${PURRLOR_ENV_FILE:-$DIR/.env}"
BIN_DIR="${PURRLOR_BIN_DIR:-/usr/local/bin}"
# shellcheck source=terms.sh
. "$DIR/terms.sh"
# shellcheck source=env.sh
. "$DIR/env.sh"
# Where new servers find the others, unless whoever sets one up says something else.
DEFAULT_RELAY=purr.meowops.net

say() { printf '\n==> %s\n' "$*"; }
warn() { printf '!!  %s\n' "$*" >&2; }
die() { warn "$*"; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

# ask VARIABLE "Question" [default] -> the variable: as the environment has it, as typed, or the default.
ask() {
  local name="$1" question="$2" default="${3-}" typed=""
  [ -z "${!name:-}" ] || return 0
  if [ -t 0 ]; then
    read -r -p "$question${default:+ [$default]}: " typed || true
  fi
  typed="${typed:-$default}"
  [ -n "$typed" ] || die "$question: needed. Run this at a terminal, or set $name."
  printf -v "$name" '%s' "$typed"
}

# yes_to VARIABLE "Question" default(yes|no) -> whether the answer is yes.
yes_to() {
  ask "$1" "$2 (yes/no)" "$3"
  case "${!1}" in y|yes|Y|Yes) return 0 ;; n|no|N|No) return 1 ;; *) die "$1 is yes or no, not '${!1}'." ;; esac
}

# secret KEY -> a new one, unless there is one: running this again keeps what there is.
secret() { [ -n "$(env_get "$1")" ] || env_set "$1" "$(openssl rand -hex 32)"; }

# Whether something listens on a TCP port of this machine.
taken() {
  if have ss; then [ -n "$(ss -Hltn "sport = :$1" 2>/dev/null)" ]; else (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; fi
}

# free KEY FIRST -> .env gets the first free port from FIRST on, unless it has one.
free() {
  local port="$2"
  [ -z "$(env_get "$1")" ] || return 0
  while taken "$port"; do port=$((port + 1)); done
  env_set "$1" "$port"
}

# ---------------------------------------------------------------------------
say "Checking this machine"
# ---------------------------------------------------------------------------

[ -n "${PURRLOR_NO_ROOT:-}" ] || [ "$(id -u)" -eq 0 ] || die "Run this as root: sudo bash $DIR/setup.sh"
if have apk; then OS=alpine; elif have apt-get; then OS=debian; else OS=other; fi
install_packages() {
  case "$OS" in
    alpine) apk add --no-cache "$@" ;;
    debian) apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "$@" ;;
    *) die "Install $* first." ;;
  esac
}
for tool in curl openssl git; do have "$tool" || install_packages "$tool" ca-certificates; done

# What it follows: the releases or every change on master, whose images are downloaded, or else the branch that was
# cloned, which is built here. SETUP_IMAGES is a folder with an image from push.sh instead.
[ -z "${SETUP_IMAGES:-}" ] || [ -f "$SETUP_IMAGES/image.txt" ] || die "There's no image in $SETUP_IMAGES: crates/deploy/push.sh puts one there."
git_() { git -c safe.directory='*' -C "$DIR" "$@"; }
CHANNEL="$(env_get PURRLOR_CHANNEL)"
if [ -z "$(env_get PURRLOR_DOMAIN)" ] && [ -z "${SETUP_IMAGES:-}" ]; then
  # The newest release that has this server in it, as purrlor looks for it.
  RELEASE=""
  while IFS= read -r tag; do
    git_ cat-file -e "$tag:crates/deploy/setup.sh" 2>/dev/null && [ "v$(git_ show "$tag:VERSION" 2>/dev/null)" = "$tag" ] || continue
    RELEASE="$tag"
    break
  done < <(git_ tag -l 'v[0-9]*' --sort=-v:refname 2>/dev/null | grep -Ex 'v[0-9]+\.[0-9]+\.[0-9]+' || true)
  BRANCH="$(git_ rev-parse --abbrev-ref HEAD 2>/dev/null || true)"
  if [ -n "${SETUP_CHANNEL:-}" ] || [ "$BRANCH" = master ] || { [ "$BRANCH" = HEAD ] && [ -n "$RELEASE" ]; }; then
    echo "  Your server can follow the releases (stable), or every change as soon as it is made (edge)."
    [ -n "$RELEASE" ] || echo "  There is no release of this Purrlor yet, so stable has to wait."
    ask SETUP_CHANNEL "Which (stable/edge)" "$([ -n "$RELEASE" ] && echo stable || echo edge)"
    case "$SETUP_CHANNEL" in
      stable) [ -n "$RELEASE" ] || die "There is no release of this Purrlor yet. Take edge, and change it later: purrlor update --stable" ;;
      edge) ;;
      build) SETUP_CHANNEL="" ;;
      *) die "SETUP_CHANNEL is stable, edge or build, not '$SETUP_CHANNEL'." ;;
    esac
    CHANNEL="$SETUP_CHANNEL"
    if [ "$CHANNEL" = stable ] && [ "$(git_ rev-parse "$RELEASE^{commit}")" != "$(git_ rev-parse HEAD)" ]; then
      git_ -c advice.detachedHead=false checkout --quiet --detach "$RELEASE" || die "Couldn't switch to $RELEASE: there are local changes. Check 'git status'."
      echo "  ok   on $RELEASE, the newest release"
      export SETUP_CHANNEL
      # This very script may just have been replaced.
      exec bash "$DIR/setup.sh"
    fi
  fi
fi
BUILDS=1
case "${SETUP_IMAGES:-$(env_get PURRLOR_IMAGES)}" in /*) BUILDS=0 ;; "") [ -z "$CHANNEL" ] || BUILDS=0 ;; esac
MEMORY=$(awk '/^MemTotal:|^SwapTotal:/ { sum += $2 } END { print int(sum / 1024) }' /proc/meminfo)
echo "  memory and swap: $MEMORY MB"
[ "$BUILDS" -eq 0 ] || [ "$MEMORY" -ge 3500 ] || warn "Building Purrlor here needs about 4 GB of memory and swap together. Add swap, or the build may be killed."
FREE=$(df -Pk "$DIR" | awk 'NR == 2 { print int($4 / 1048576) }')
echo "  free disk: $FREE GB"
[ "$BUILDS" -eq 0 ] || [ "$FREE" -ge 10 ] || warn "The build and the images need about 10 GB, before anyone uploads anything."

if ! have docker; then
  say "Installing Docker"
  if [ "$OS" = alpine ]; then install_packages docker docker-cli-compose; else curl -fsSL https://get.docker.com | sh; fi
  if have systemctl; then systemctl enable --now docker; elif have rc-update; then rc-update add docker default; rc-service docker start; fi
fi
docker compose version >/dev/null 2>&1 || die "Docker is here but 'docker compose' isn't: install the compose plugin, then run this again."
for _ in $(seq 1 30); do docker info >/dev/null 2>&1 && break; sleep 1; done
docker info >/dev/null 2>&1 || die "Docker's daemon isn't running."
echo "  ok   Docker"

# ---------------------------------------------------------------------------
say "Settings ($ENV_FILE)"
# ---------------------------------------------------------------------------

umask 077
[ ! -f "$ENV_FILE" ] || echo "  There are settings here already. Their secrets and ports are kept."
touch "$ENV_FILE"
chmod 600 "$ENV_FILE"
[ -z "${SETUP_IMAGES:-}" ] || env_set PURRLOR_IMAGES "${SETUP_IMAGES%/}"
[ -z "$CHANNEL" ] || env_set PURRLOR_CHANNEL "$CHANNEL"

# The Purrlor before this one, if it's here, owns the name `purrlor` and its usual ports.
NAME=purrlor
if [ -e "$BIN_DIR/purrlor" ] && [ "$(readlink -f "$BIN_DIR/purrlor")" != "$DIR/purrlor" ]; then
  NAME=purrlor-next
  echo "  Another purrlor is installed here, so this one's command is purrlor-next. That one isn't touched."
fi

DOMAIN="$(env_get PURRLOR_DOMAIN)"
if [ -n "$DOMAIN" ]; then
  [ -z "${SETUP_DOMAIN:-}" ] || [ "$SETUP_DOMAIN" = "$DOMAIN" ] || die "This server is $DOMAIN, and that can't be changed: people's names end in it."
  echo "  server name: $DOMAIN (it can't be changed)"
else
  echo "  The server's name is what comes after people's names, and its address: purr.example.com, say. It can't be"
  echo "  changed later. Moving in from the Matrix Purrlor, give the address people open: they are renamed to it."
  ask SETUP_DOMAIN "Server name"
  DOMAIN="$(printf '%s' "$SETUP_DOMAIN" | tr '[:upper:]' '[:lower:]')"
  printf '%s' "$DOMAIN" | grep -Eq '^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*$' || die "'$DOMAIN' isn't a domain name."
  env_set PURRLOR_DOMAIN "$DOMAIN"
fi
[ -n "$(env_get PURRLOR_ORIGIN)" ] || env_set PURRLOR_ORIGIN "https://$DOMAIN"
[ -n "$(env_get COMPOSE_PROJECT_NAME)" ] || env_set COMPOSE_PROJECT_NAME "${COMPOSE_PROJECT_NAME:-purrlor-next}"
secret POSTGRES_PASSWORD

# Who does HTTPS. Something on 80 or 443 already means something in front.
if [ -z "$(env_get PURRLOR_HTTPS_HERE)" ]; then
  if [ "$NAME" = purrlor-next ] || taken 80 || taken 443; then DEFAULT=front; else DEFAULT=here; fi
  echo "  HTTPS: 'here' means this machine gets certificates itself (Caddy, ports 80 and 443). 'front' means a proxy you"
  echo "  have already (nginx, Cloudflare Tunnel) does it and sends to a port here."
  ask SETUP_HTTPS "HTTPS here or in front" "$DEFAULT"
  case "$SETUP_HTTPS" in here) env_set PURRLOR_HTTPS_HERE yes ;; front) env_set PURRLOR_HTTPS_HERE no ;; *) die "'$SETUP_HTTPS' is neither here nor front." ;; esac
fi
HERE="$(env_get PURRLOR_HTTPS_HERE)"

# Where it sends to: this machine itself, or its address in the local network.
if [ "$HERE" = no ] && [ -z "$(env_get PURRLOR_BIND)" ]; then
  mine="$(ip -4 -o addr show 2>/dev/null | awk '{ sub("/.*", "", $4); print $4 }' | tr '\n' ' ' || true)"
  echo "  If that proxy runs on this machine, keep 127.0.0.1. If it's on another one, give the address it reaches this"
  echo "  one at in your network. This machine has: ${mine:-?}"
  ask SETUP_BIND "Address the proxy sends to" 127.0.0.1
  [ "$SETUP_BIND" != 0.0.0.0 ] || die "Not 0.0.0.0: there's no HTTPS on that port. Give the private address."
  case " $mine " in
    *" $SETUP_BIND "*) ;;
    *) [ "$SETUP_BIND" = 127.0.0.1 ] || die "$SETUP_BIND isn't an address of this machine. It has: ${mine:-?}" ;;
  esac
  env_set PURRLOR_BIND "$SETUP_BIND"
fi
BIND="$(env_get PURRLOR_BIND)"
BIND="${BIND:-127.0.0.1}"

# Beside the Purrlor before this one, ports of their own: it has 8080, 7880 to 7882 and 1935.
if [ "$NAME" = purrlor-next ]; then free PURRLOR_PORT 8180; else free PURRLOR_PORT 8080; fi

if [ -z "$(env_get PURRLOR_SIGN_UP)" ]; then
  ask SETUP_SIGN_UP "Can anyone make an account (on), or only you, for them (off)?" off
  case "$SETUP_SIGN_UP" in on|off) env_set PURRLOR_SIGN_UP "$SETUP_SIGN_UP" ;; *) die "on or off, not '$SETUP_SIGN_UP'." ;; esac
fi

# This machine's address as the world reaches it, for what doesn't go through a proxy: sound and pictures.
public_ip() {
  local found=""
  if [ -z "${SETUP_IP:-}" ]; then
    ! have ip || found="$(ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' || true)"
    case "$found" in
      10.*|192.168.*|172.1[6-9].*|172.2[0-9].*|172.3[01].*|100.6[4-9].*|100.[7-9][0-9].*|100.1[01][0-9].*|100.12[0-7].*)
        echo "  This machine is behind a router ($found). Calls and streams need the router's address, as the internet sees it."
        found="" ;;
      *) echo "  Calls and streams need this machine's public address. Behind a router, give the router's." ;;
    esac
    ask SETUP_IP "Public IP address" "$found"
  fi
  printf '%s' "$SETUP_IP" | grep -Eq '^[0-9]{1,3}(\.[0-9]{1,3}){3}$' || die "'$SETUP_IP' isn't an IPv4 address."
}

# Whether an earlier run, or someone by hand, turned a part on.
on() { case ",$(env_get COMPOSE_PROFILES)," in *",$1,"*) return 0 ;; *) return 1 ;; esac; }

profiles=()
[ "$HERE" = no ] || profiles+=(https)

! on calls || SETUP_CALLS="${SETUP_CALLS:-yes}"
if yes_to SETUP_CALLS "Turn on voice and video calls?" yes; then
  profiles+=(calls)
  secret PURRLOR_LIVEKIT_SECRET
  if [ -z "$(env_get PURRLOR_LIVEKIT)" ]; then
    case "$HERE-$DOMAIN" in no-*.*.*) echo "  The certificate has to cover this name too. One for *.${DOMAIN#*.} covers calls-$DOMAIN, but not calls.$DOMAIN." ;; esac
    ask SETUP_CALLS_DOMAIN "Name for calls (another DNS record to this machine)" "calls.$DOMAIN"
    env_set PURRLOR_LIVEKIT "wss://$SETUP_CALLS_DOMAIN"
    [ "$HERE" = no ] || env_set PURRLOR_CALLS_SITE "$SETUP_CALLS_DOMAIN"
  fi
  if [ -z "$(env_get PURRLOR_LIVEKIT_IP)" ]; then public_ip; env_set PURRLOR_LIVEKIT_IP "$SETUP_IP"; fi
  if [ "$NAME" = purrlor-next ]; then free PURRLOR_LIVEKIT_PORT 7980; free PURRLOR_RTC_TCP 7981; free PURRLOR_RTC_UDP 7982
  else free PURRLOR_LIVEKIT_PORT 7880; free PURRLOR_RTC_TCP 7881; free PURRLOR_RTC_UDP 7882; fi
else
  env_set PURRLOR_LIVEKIT ""
  env_set PURRLOR_CALLS_SITE ""
fi

# What streams need is always there, so that an admin can switch them on and off in the app. The answer is how it starts.
! on streams || [ "$(env_get PURRLOR_STREAMS_START)" = off ] || SETUP_STREAMS="${SETUP_STREAMS:-yes}"
if yes_to SETUP_STREAMS "Turn on live streams (OBS and browsers)? An admin can change it in the app" no; then
  env_set PURRLOR_STREAMS_START on
  if [ -z "$(env_get PURRLOR_MEDIAMTX_IP)" ]; then public_ip; env_set PURRLOR_MEDIAMTX_IP "$SETUP_IP"; fi
else
  env_set PURRLOR_STREAMS_START off
  # Without it, one can go live with OBS and not from a browser.
  [ -n "$(env_get PURRLOR_MEDIAMTX_IP)" ] || env_set PURRLOR_MEDIAMTX_IP "$(env_get PURRLOR_LIVEKIT_IP)"
fi
profiles+=(streams)
secret PURRLOR_MEDIAMTX_SECRET
if [ "$NAME" = purrlor-next ]; then free PURRLOR_RTMP_PORT 1936; free PURRLOR_WEBRTC_PORT 8190
else free PURRLOR_RTMP_PORT 1935; free PURRLOR_WEBRTC_PORT 8189; fi
if [ -z "$(env_get PURRLOR_STREAMS)" ]; then
  rtmp="$(env_get PURRLOR_RTMP_PORT)"
  if [ "$rtmp" = 1935 ]; then env_set PURRLOR_STREAMS "rtmp://$DOMAIN/live"; else env_set PURRLOR_STREAMS "rtmp://$DOMAIN:$rtmp/live"; fi
fi
! on old || profiles+=(old)
env_set COMPOSE_PROFILES "$(IFS=,; echo "${profiles[*]}")"

# ---------------------------------------------------------------------------
say "Firewall"
# ---------------------------------------------------------------------------

ports=()
[ "$HERE" = no ] || ports+=(80/tcp 443/tcp 443/udp)
! on calls || ports+=("$(env_get PURRLOR_RTC_TCP)/tcp" "$(env_get PURRLOR_RTC_UDP)/udp")
! on streams || ports+=("$(env_get PURRLOR_RTMP_PORT)/tcp" "$(env_get PURRLOR_WEBRTC_PORT)/udp")
if [ "${#ports[@]}" -eq 0 ]; then
  echo "  ok   nothing to open"
elif have ufw && ufw status 2>/dev/null | grep -q '^Status: active'; then
  echo "  ufw is active. Purrlor needs: ${ports[*]} (and SSH stays open)."
  if yes_to SETUP_FIREWALL "Open those ports in ufw?" yes; then
    ufw allow OpenSSH >/dev/null 2>&1 || ufw allow 22/tcp >/dev/null
    for port in "${ports[@]}"; do ufw allow "$port" >/dev/null; done
    echo "  ok   opened"
  fi
else
  echo "  ok   no local firewall to change (ufw isn't active)"
fi
[ "${#ports[@]}" -eq 0 ] || echo "  If your provider has a firewall of its own, open these there too: ${ports[*]}"
[ "${#ports[@]}" -eq 0 ] || echo "  Behind a router, have it forward them to this machine: they don't go through the proxy."

# ---------------------------------------------------------------------------
say "Getting the server and starting it"
# ---------------------------------------------------------------------------

compose() {
  COMPOSE_PROJECT_NAME="$(env_get COMPOSE_PROJECT_NAME)" docker compose --project-directory "$DIR" -f "$DIR/compose.yml" --env-file "$ENV_FILE" "$@"
}
"$DIR/purrlor" get-image
terms_ready
compose up -d --remove-orphans
PORT="$(env_get PURRLOR_PORT)"
echo "  waiting for it to answer"
for i in $(seq 1 90); do
  ! curl -fsS -m 3 --noproxy '*' "http://$BIND:$PORT/healthz" >/dev/null 2>&1 || break
  [ "$i" -lt 90 ] || die "It didn't start. 'docker compose -f $DIR/compose.yml logs purrlor' says why."
  sleep 2
done
echo "  ok   the server answers"

# ---------------------------------------------------------------------------
say "The first admin"
# ---------------------------------------------------------------------------

if compose exec -T purrlor purrlor-server status </dev/null | grep -Eq '^admins +0$'; then
  echo "  If people are to come over from the Matrix Purrlor: a name that nobody has there, yours neither."
  ask SETUP_ADMIN "Name for your account (2 to 32 of a-z, 0-9, dot, dash, underscore)"
  if [ -z "${SETUP_ADMIN_PASSWORD:-}" ]; then
    [ -t 0 ] || die "Set SETUP_ADMIN_PASSWORD, or run this at a terminal."
    while true; do
      read -r -s -p "Password (at least 8 characters): " SETUP_ADMIN_PASSWORD; echo
      read -r -s -p "Type it again: " again; echo
      if [ "${#SETUP_ADMIN_PASSWORD}" -ge 8 ] && [ "$SETUP_ADMIN_PASSWORD" = "$again" ]; then break; fi
      echo "  (too short, or they didn't match)"
    done
  fi
  # On standard input, never on a command line.
  printf '%s' "$SETUP_ADMIN_PASSWORD" | compose exec -T purrlor purrlor-server account "$SETUP_ADMIN" admin
else
  echo "  ok   there is one already"
fi

# ---------------------------------------------------------------------------
say "Other servers"
# ---------------------------------------------------------------------------

if compose exec -T purrlor purrlor-server relay </dev/null | grep -q '^Nobody has chosen'; then
  if [ "$DOMAIN" = "$DEFAULT_RELAY" ]; then relay=own; else relay="$DEFAULT_RELAY"; fi
  echo "  A relay keeps a list of servers that find each other through it. This one then knows them all by itself:"
  echo "  people can join Spaces there, and everyone's public posts are shared. The relay hears this server's name"
  echo "  and nothing that people write. Give another relay's name, 'none', or 'own' to be one for others."
  ask SETUP_RELAY "Relay" "$relay"
  case "$SETUP_RELAY" in
    none) compose exec -T purrlor purrlor-server relay none </dev/null ;;
    own) compose exec -T purrlor purrlor-server relay on </dev/null ;;
    *) compose exec -T purrlor purrlor-server relay add "$SETUP_RELAY" </dev/null ;;
  esac
  echo "  '$NAME relay' shows it and changes it."
else
  echo "  ok   a relay, or none, is chosen already"
fi

# ---------------------------------------------------------------------------
say "The $NAME command and backups"
# ---------------------------------------------------------------------------

mkdir -p "$BIN_DIR"
chmod +x "$DIR/purrlor"
ln -sfn "$DIR/purrlor" "$BIN_DIR/$NAME"
echo "  ok   $BIN_DIR/$NAME"
if yes_to SETUP_BACKUPS "Back up every night?" yes; then
  "$BIN_DIR/$NAME" backup schedule daily || warn "Nothing is backed up by itself yet (the reason is above). Everything else is set up."
fi

say "Done: Purrlor is at $(env_get PURRLOR_ORIGIN)"
if [ "$HERE" = no ]; then
  site="$DIR/nginx.conf"
  {
    cat <<NGINX
# Purrlor behind nginx, written by setup.sh: put it where nginx keeps its sites, on the machine nginx runs on, set
# where the certificates are, then: nginx -t && systemctl reload nginx
map \$http_upgrade \$purrlor_next_connection { default upgrade; "" ""; }

server {
    listen 80;
    server_name $DOMAIN$(! on calls || printf ' %s' "$(env_get PURRLOR_LIVEKIT | sed 's#^wss*://##')");
    return 301 https://\$host\$request_uri;
}

server {
    listen 443 ssl;
    server_name $DOMAIN;
    ssl_certificate /etc/letsencrypt/live/$DOMAIN/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/$DOMAIN/privkey.pem;

    # Files come in parts of 8 MB.
    client_max_body_size 9m;
    proxy_http_version 1.1;
    proxy_set_header Host \$host;
    # The server believes the last address in this.
    proxy_set_header X-Forwarded-For \$proxy_add_x_forwarded_for;
    proxy_set_header Upgrade \$http_upgrade;
    proxy_set_header Connection \$purrlor_next_connection;
    # The live connection stays open.
    proxy_read_timeout 1h;

    location / {
        proxy_pass http://$BIND:$PORT;
    }
    location /api/v1/streams/ {
        proxy_buffering off;
        proxy_cache off;
        proxy_pass http://$BIND:$PORT;
    }
}
NGINX
    if on calls; then
      calls="$(env_get PURRLOR_LIVEKIT | sed 's#^wss*://##')"
      cat <<NGINX

server {
    listen 443 ssl;
    server_name $calls;
    ssl_certificate /etc/letsencrypt/live/$calls/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/$calls/privkey.pem;

    location / {
        proxy_http_version 1.1;
        proxy_set_header Host \$host;
        proxy_set_header X-Forwarded-For \$proxy_add_x_forwarded_for;
        proxy_set_header Upgrade \$http_upgrade;
        proxy_set_header Connection \$purrlor_next_connection;
        proxy_read_timeout 1h;
        proxy_pass http://$BIND:$(env_get PURRLOR_LIVEKIT_PORT);
    }
}
NGINX
    fi
  } > "$site"
  chmod 644 "$site"
  echo "  For nginx, $site has all of this: set where the certificates are, and put it on the machine nginx runs on."
  echo "  What's in front has to send https://$DOMAIN to http://$BIND:$PORT, with:"
  echo "    - X-Forwarded-For set to the visitor's address (nginx: proxy_set_header X-Forwarded-For \$proxy_add_x_forwarded_for;)"
  echo "    - websockets passed on, for /api/v1/live (nginx: proxy_http_version 1.1; and the Upgrade and Connection headers)"
  echo "    - requests of up to 9 MB let through (client_max_body_size 9m;), since files come in parts of 8"
  echo "    - answers under /api/v1/streams/ neither held back nor cached (proxy_buffering off;)"
  ! on calls || echo "  and $(env_get PURRLOR_LIVEKIT) to http://$BIND:$(env_get PURRLOR_LIVEKIT_PORT), websockets too."
else
  calls=""
  ! on calls || calls=" and $(env_get PURRLOR_CALLS_SITE)"
  echo "  Point DNS for $DOMAIN$calls at this machine. Certificates come by themselves."
fi
terms_say
echo "  Then: sudo $NAME doctor"
