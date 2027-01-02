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
#   SETUP_TURN (yes|no: a relay for calls)  SETUP_TURN_DOMAIN (a name|none)  SETUP_TURN_UDP (its port)
#   SETUP_OLD (yes|no: an old Purrlor is to be brought over)  SETUP_ORIGIN (where to try it until then)  SETUP_OLD_AT (the
#   address nginx reaches the old one at)  SETUP_ROOM (skip)  SETUP_RTC_TCP SETUP_RTC_UDP SETUP_RTMP_PORT SETUP_WEBRTC_PORT (ports)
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

# What Docker's containers have of this machine's ports, also those that stand still: "8080 80/tcp".
DOCKERS=""
# taken PORT [udp] -> whether something has that port of this machine.
taken() {
  ! grep -Eq "^$1 [0-9]+/${2:-tcp}\$" <<<"$DOCKERS" || return 0
  if have ss; then [ -n "$(ss "$([ -z "${2:-}" ] && echo -Hltn || echo -Hlun)" "sport = :$1" 2>/dev/null)" ]
  else [ -z "${2:-}" ] && (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; fi
}

# free KEY FIRST [udp] [WANTED] -> .env gets the port that is WANTED, or else the first free one from FIRST on, unless it has one.
free() {
  local port="$2"
  if [ -n "${4:-}" ]; then
    [ "$4" != "$(env_get "$1")" ] || return 0
    { printf '%s' "$4" | grep -Eq '^[0-9]{1,5}$' && [ "$4" -ge 1 ] && [ "$4" -le 65535 ]; } || die "'$4' isn't a port."
    ! taken "$4" "${3:-}" || die "Port $4 is taken on this machine."
    env_set "$1" "$4"
    return 0
  fi
  [ -z "$(env_get "$1")" ] || return 0
  while taken "$port" "${3:-}"; do port=$((port + 1)); done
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

ROOT="$(git -c safe.directory='*' -C "$DIR" rev-parse --show-toplevel 2>/dev/null || dirname "$(dirname "$DIR")")"
# A Purrlor before this one that runs here, on Matrix: the folder it is in, and the address it has for what's in front.
TODAY="" TODAY_AT=""
# look_around -> those two, and what Docker's containers have. Stops if something here isn't to be touched. Nothing was
# changed yet when it is first asked.
look_around() {
  local project there link
  if have docker && docker info >/dev/null 2>&1; then
    DOCKERS="$(docker ps -aq | xargs -r docker inspect -f '{{range $inside, $all := .HostConfig.PortBindings}}{{range $all}}{{.HostPort}} {{$inside}}{{"\n"}}{{end}}{{end}}' 2>/dev/null || true)"
    there="$(docker ps -a --filter label=com.docker.compose.service=token-server --format '{{.Label "com.docker.compose.project.config_files"}} {{.Ports}}' 2>/dev/null | grep -m1 '/deploy/docker-compose.yml ' || true)"
    TODAY="${there%%/deploy/docker-compose.yml *}"
    TODAY_AT="$(printf '%s' "${there##*/deploy/docker-compose.yml }" | sed -n 's/^\([0-9.]*\):3001->.*/\1/p')"
    # Another server of the rebuild. Its name for Docker is the one this would have, so this would take its place, and lock
    # itself out of the database there.
    project="$(env_get COMPOSE_PROJECT_NAME)"
    project="${project:-${COMPOSE_PROJECT_NAME:-purrlor-next}}"
    while IFS= read -r there; do
      [ -z "$there" ] || [ "$(readlink -f "$there")" = "$DIR" ] || [ ! -e "$there/compose.yml" ] || another "$there"
    done < <(docker ps -a --filter "label=com.docker.compose.project=$project" --format '{{.Label "com.docker.compose.project.working_dir"}}' 2>/dev/null | sort -u)
    if [ -z "$(env_get POSTGRES_PASSWORD)" ] && docker volume ls -q 2>/dev/null | grep -qx "${project}_database"; then
      die "Docker still has the data of a server that was here before (the volume ${project}_database), and its password isn't in
$ENV_FILE. Nothing was changed. If that server is to go on, put its .env back there. If not, delete what it left:
docs/server.md, \"Removing a server\", says how and what is lost."
    fi
  fi
  for link in purrlor purrlor-next; do
    there="$(readlink -f "$BIN_DIR/$link" 2>/dev/null || true)"
    # Only this one has an env.sh beside it. The Purrlor before it hasn't.
    [ ! -e "$there" ] || [ "$there" = "$DIR/purrlor" ] || [ ! -f "$(dirname "$there")/env.sh" ] || another "$(dirname "$there")"
    [ -n "$TODAY" ] || case "$there" in */deploy/purrlor) [ -f "$(dirname "$there")/env.sh" ] || [ ! -e "$there" ] || TODAY="${there%/deploy/purrlor}" ;; esac
  done
  if [ -n "$TODAY" ] && [ "$(readlink -f "$TODAY")" = "$(readlink -f "$ROOT")" ]; then
    die "$ROOT is the folder that today's Purrlor runs from, and updates of either would move the other. Nothing was changed.
Get this one a folder of its own: git clone $(git -c safe.directory='*' -C "$DIR" remote get-url origin 2>/dev/null || echo '<where it comes from>') $ROOT-next
Then: sudo bash $ROOT-next/crates/deploy/setup.sh"
  fi
}
# another FOLDER -> there is another server of the rebuild on this machine, in that folder.
another() {
  die "There is another server of this Purrlor on this machine already, in $1. Two would share their
containers, data and nightly jobs, so nothing was changed. To bring that one up to date: sudo $1/purrlor update
To have a new one instead, remove that one first: docs/server.md, \"Removing a server\", says how and what is lost."
}
look_around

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
# Today's Purrlor is in use meanwhile, and a build takes all there is of the machine for a long time.
if [ -n "$TODAY" ] && [ "$BUILDS" -eq 1 ] && [ "${SETUP_CHANNEL-none}" != "" ] && [ -z "$(env_get POSTGRES_PASSWORD)" ]; then
  die "This branch has no image to download, so it would be built here, while people use today's Purrlor on this machine. Build
it on another one with crates/deploy/push.sh, and give the folder: sudo SETUP_IMAGES=<folder> bash $DIR/setup.sh
To build it here all the same: SETUP_CHANNEL=build"
fi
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
# What Alpine has as a package of its own, and builds need.
if [ "$BUILDS" -eq 1 ] && [ "$OS" = alpine ] && ! docker buildx version >/dev/null 2>&1; then install_packages docker-cli-buildx; fi
echo "  ok   Docker"

# An old Purrlor comes here with everything, and if it runs on this machine, both do for a while. Whether there is room is
# known before anything is fetched: today's data, five times in all. Two backups and one unpacked, the copy of it that the
# import reads and people sign in against, and what comes along.
LIVES="$(env_get PURRLOR_TRIAL)"
[ -z "$TODAY" ] || echo "  Today's Purrlor runs here too, in $TODAY. Nothing of it is touched."
if [ -z "$(env_get PURRLOR_DOMAIN)" ]; then
  if yes_to SETUP_OLD "Will an old Purrlor (the one on Matrix) be brought over to this server?" "$([ -n "$TODAY" ] && echo yes || echo no)"; then LIVES=yes; fi
fi
if [ -n "$LIVES" ] && [ -n "$TODAY" ] && [ -z "$(env_get POSTGRES_PASSWORD)" ] && [ "${SETUP_ROOM:-}" != skip ]; then
  gb() { awk -v kb="$1" 'BEGIN { printf "%.1f GB", kb / 1048576 }'; }
  room() { df -Pk "$1" | awk 'NR == 2 { print $4 }'; }
  disk() { df -Pk "$1" | awk 'NR == 2 { print $1 }'; }
  holds=0
  while IFS= read -r folder; do
    [ -d "$folder" ] || continue
    holds=$((holds + $(du -sk "$folder" 2>/dev/null | awk '{ print $1 }')))
  done < <(docker ps -a --filter label=com.docker.compose.service=matrix --format '{{.Label "com.docker.compose.project.config_files"}} {{.ID}}' | grep -F "$TODAY/deploy/docker-compose.yml " | sed 's/.* //' \
    | xargs -r docker inspect -f '{{range .Mounts}}{{if eq .Type "volume"}}{{.Source}}{{"\n"}}{{end}}{{end}}' 2>/dev/null | sort -u || true)
  docked="$(docker info -f '{{.DockerRootDir}}' 2>/dev/null || true)"
  [ -d "$docked" ] || docked="$DIR"
  # Docker's disk gets 2 GB of images besides.
  in_docker=$((holds * 2 + 2 * 1048576)) in_files=$((holds * 3 + 1048576))
  echo "  today's Purrlor holds $(gb "$holds")"
  short() { # FOLDER NEEDED
    local free; free="$(room "$1")"
    echo "  moving it takes up to $(gb "$2") on the disk with $1, which has $(gb "$free") free"
    [ "$free" -ge "$2" ] || die "$(gb $(($2 - free))) are missing there. Nothing was changed. Free that much (old backups in $TODAY/backups, perhaps), or put in
another disk. If you know better: SETUP_ROOM=skip"
  }
  if [ "$(disk "$docked")" = "$(disk "$DIR")" ]; then short "$DIR" $((in_docker + in_files)); else short "$docked" "$in_docker"; short "$DIR" "$in_files"; fi
  # PostgreSQL, the server, LiveKit, MediaMTX and the old server's copy.
  spare=$(awk '/^MemAvailable:|^SwapFree:/ { sum += $2 } END { print int(sum / 1024) }' /proc/meminfo)
  echo "  memory and swap that nothing uses: $spare MB, of which both together need about 1500"
  [ "$spare" -ge 1500 ] || die "$((1500 - spare)) MB of memory are missing for both at once. Nothing was changed. Add swap. If you know better: SETUP_ROOM=skip"
fi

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
if [ -n "$TODAY" ] || { [ -e "$BIN_DIR/purrlor" ] && [ "$(readlink -f "$BIN_DIR/purrlor")" != "$DIR/purrlor" ]; }; then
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
  # Until the old one has moved in, its own address leads to it, so this one needs another to be tried at.
  if [ -n "$LIVES" ]; then
    echo "  Until the day of the switch $DOMAIN goes on leading to the old one, so this one needs another address to be"
    echo "  tried at: a second DNS record, and a certificate for it where your HTTPS is."
    ask SETUP_ORIGIN "Address to try it at" "new.$DOMAIN"
    case "$SETUP_ORIGIN" in
      http://localhost:*) TRIAL="$SETUP_ORIGIN" ;;
      *) TRIAL="${SETUP_ORIGIN#https://}"; TRIAL="https://$(printf '%s' "${TRIAL%/}" | tr '[:upper:]' '[:lower:]')" ;;
    esac
    printf '%s' "${TRIAL#*://}" | grep -Eq '^[a-z0-9.-]+(:[0-9]+)?$' || die "'$SETUP_ORIGIN' isn't an address."
    [ "$TRIAL" != "https://$DOMAIN" ] || die "$DOMAIN leads to the old one until the switch. Give another, such as new.$DOMAIN"
    env_set PURRLOR_TRIAL "$TRIAL"
    env_set PURRLOR_ORIGIN "$TRIAL"
  fi
  env_set PURRLOR_DOMAIN "$DOMAIN"
fi
TRIAL="$(env_get PURRLOR_TRIAL)"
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
if [ "$HERE" = yes ] && [ -n "$TRIAL" ] && [ "$(env_get PURRLOR_ORIGIN)" = "$TRIAL" ]; then env_set PURRLOR_SITE "${TRIAL#*://}"; fi

# Where it sends to: this machine itself, or its address in the local network.
if [ "$HERE" = no ] && [ -z "$(env_get PURRLOR_BIND)" ]; then
  mine="$(ip -4 -o addr show 2>/dev/null | awk '{ sub("/.*", "", $4); print $4 }' | tr '\n' ' ' || true)"
  echo "  If that proxy runs on this machine, keep 127.0.0.1. If it's on another one, give the address it reaches this"
  echo "  one at in your network. This machine has: ${mine:-?}"
  [ -z "$TODAY_AT" ] || echo "  For today's Purrlor it is $TODAY_AT."
  ask SETUP_BIND "Address the proxy sends to" "${TODAY_AT:-127.0.0.1}"
  [ "$SETUP_BIND" != 0.0.0.0 ] || die "Not 0.0.0.0: there's no HTTPS on that port. Give the private address."
  case " $mine " in
    *" $SETUP_BIND "*) ;;
    *) [ "$SETUP_BIND" = 127.0.0.1 ] || die "$SETUP_BIND isn't an address of this machine. It has: ${mine:-?}" ;;
  esac
  env_set PURRLOR_BIND "$SETUP_BIND"
fi
BIND="$(env_get PURRLOR_BIND)"
BIND="${BIND:-127.0.0.1}"

# Beside the Purrlor before this one, ports of their own: it has 8080, 7880 to 7882 and 7885, which stay its own also
# when it stands still.
if [ "$NAME" = purrlor-next ]; then free PURRLOR_PORT 8180; else free PURRLOR_PORT 8080; fi

if [ -n "$TRIAL" ] && [ -z "$(env_get PURRLOR_SIGN_UP)" ]; then
  env_set PURRLOR_SIGN_UP off
  echo "  Nobody can make an account until the old one has moved in, since names of people there aren't to be taken."
  echo "  Afterwards an admin can change it in the app."
elif [ -z "$(env_get PURRLOR_SIGN_UP)" ]; then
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
    calls="calls.$DOMAIN"
    case "$HERE-$DOMAIN" in no-*.*.*) calls="calls-$DOMAIN" ;; esac
    ask SETUP_CALLS_DOMAIN "Name for calls (another DNS record to this machine)" "$calls"
    # Of today's settings only this one is looked at, to compare.
    [ -z "$TODAY" ] || [ ! -f "$TODAY/.env" ] || ! sed -n 's/^PURRLOR_LIVEKIT_URL=//p' "$TODAY/.env" | grep -Eq "//$SETUP_CALLS_DOMAIN([:/].*)?\$" \
      || die "$SETUP_CALLS_DOMAIN is where today's Purrlor has its calls. Give another name."
    env_set PURRLOR_LIVEKIT "wss://$SETUP_CALLS_DOMAIN"
    [ "$HERE" = no ] || env_set PURRLOR_CALLS_SITE "$SETUP_CALLS_DOMAIN"
  fi
  if [ -z "$(env_get PURRLOR_LIVEKIT_IP)" ]; then public_ip; env_set PURRLOR_LIVEKIT_IP "$SETUP_IP"; fi
  if [ "$NAME" = purrlor-next ]; then rtc=7980; else rtc=7880; fi
  free PURRLOR_LIVEKIT_PORT "$rtc"
  free PURRLOR_RTC_TCP $((rtc + 1)) "" "${SETUP_RTC_TCP:-}"
  free PURRLOR_RTC_UDP $((rtc + 2)) udp "${SETUP_RTC_UDP:-}"

  # A relay, for networks that let neither of those ports through.
  relays=no
  [ -z "$(env_get PURRLOR_TURN_UDP)" ] || SETUP_TURN="${SETUP_TURN:-yes}"
  # Today's has one if its LiveKit was told so.
  [ -z "$TODAY" ] || ! sed -n '/^turn:/,/^[a-z]/p' "$TODAY/deploy/livekit.yaml" 2>/dev/null | grep -Eq '^ +enabled: *true' || relays=yes
  [ "$relays" = no ] || echo "  Today's Purrlor has a relay for calls."
  if yes_to SETUP_TURN "Add a relay for calls, for people whose network blocks the usual ports? It needs one more port" "$relays"; then
    if [ "$NAME" = purrlor-next ]; then turn=3479; else turn=3478; fi
    free PURRLOR_TURN_UDP "$turn" udp "${SETUP_TURN_UDP:-}"
    if [ "$HERE" = no ] && { [ -z "$(env_get PURRLOR_TURN)" ] || [ -n "${SETUP_TURN_DOMAIN:-}" ]; }; then
      echo "  Networks that let only HTTPS through need it at port 443 too, under a name of its own. What's in front has to"
      echo "  pass that name on (docs/server.md, \"Strict networks\"), so say none unless you want to set that up."
      ask SETUP_TURN_DOMAIN "Name for the relay, or none" none
      if [ "$SETUP_TURN_DOMAIN" = none ]; then env_set PURRLOR_TURN ""; env_set PURRLOR_TURN_TLS ""
      else
        printf '%s' "$SETUP_TURN_DOMAIN" | grep -Eq '^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$' || die "'$SETUP_TURN_DOMAIN' isn't a domain name."
        env_set PURRLOR_TURN "$SETUP_TURN_DOMAIN"
        if [ "$NAME" = purrlor-next ]; then free PURRLOR_TURN_TLS 5350; else free PURRLOR_TURN_TLS 5349; fi
      fi
    fi
  else SETUP_TURN=no; fi
else
  env_set PURRLOR_LIVEKIT ""
  env_set PURRLOR_CALLS_SITE ""
  SETUP_TURN=no
fi
[ "$SETUP_TURN" != no ] || for key in PURRLOR_TURN_UDP PURRLOR_TURN PURRLOR_TURN_TLS; do [ -z "$(env_get "$key")" ] || env_set "$key" ""; done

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
if [ "$NAME" = purrlor-next ]; then rtmp=1936 webrtc=8190; else rtmp=1935 webrtc=8189; fi
free PURRLOR_RTMP_PORT "$rtmp" "" "${SETUP_RTMP_PORT:-}"
free PURRLOR_WEBRTC_PORT "$webrtc" udp "${SETUP_WEBRTC_PORT:-}"
if [ -z "$(env_get PURRLOR_STREAMS)" ] || [ -n "${SETUP_RTMP_PORT:-}" ]; then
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
[ -z "$(env_get PURRLOR_TURN_UDP)" ] || ports+=("$(env_get PURRLOR_TURN_UDP)/udp")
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
if [ "${#ports[@]}" -gt 0 ]; then
  echo "  Behind a router, have it forward them to this machine, each to the same number: they don't go through the proxy."
  echo "  If it sends one of them to another machine already, set another and run this again (here: 17981 and so on):"
  echo "    SETUP_RTC_TCP (now $(env_get PURRLOR_RTC_TCP))  SETUP_RTC_UDP ($(env_get PURRLOR_RTC_UDP))  SETUP_RTMP_PORT ($(env_get PURRLOR_RTMP_PORT))  SETUP_WEBRTC_PORT ($(env_get PURRLOR_WEBRTC_PORT))"
fi

# ---------------------------------------------------------------------------
say "Getting the server and starting it"
# ---------------------------------------------------------------------------

compose() {
  COMPOSE_PROJECT_NAME="$(env_get COMPOSE_PROJECT_NAME)" docker compose --project-directory "$DIR" -f "$DIR/compose.yml" --env-file "$ENV_FILE" "$@"
}
# Never a build that nobody asked for beside today's Purrlor.
if [ -n "$TODAY" ] && [ "$BUILDS" -eq 0 ]; then PURRLOR_NO_BUILD=1 "$DIR/purrlor" get-image; else "$DIR/purrlor" get-image; fi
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

if [ -n "$TRIAL" ]; then
  if compose exec -T purrlor purrlor-server status </dev/null | grep -Eq '^admins +0$'; then
    echo "  None yet. An account made now would be in the way of whoever has that name on the old Purrlor, and then nothing"
    echo "  could be brought over. Once it is, people have the names and passwords they had there, and you make yourself"
    echo "  an admin: sudo $NAME user admin <your name>"
  else
    echo "  ok   there is one already"
  fi
elif compose exec -T purrlor purrlor-server status </dev/null | grep -Eq '^admins +0$'; then
  echo "  If an old Purrlor is ever to be brought over here, the name has to be one that nobody has there."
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
# nginx_site ADDRESS [moved] -> nginx's part, for that address. With `moved`, the old Purrlor has come over: it is there to
# read in, and where this one was tried leads to the address that people know.
nginx_site() {
  local host calls="" trial=""
  host="$(printf '%s' "$1" | sed -E 's#^[a-z]+://##; s#:[0-9]+$##')"
  ! on calls || calls="$(env_get PURRLOR_LIVEKIT | sed 's#^wss*://##')"
  [ "${2:-}" != moved ] || trial="$(printf '%s' "$TRIAL" | sed -E 's#^[a-z]+://##; s#:[0-9]+$##')"
  cat <<NGINX
# Purrlor behind nginx, written by setup.sh: put it where nginx keeps its sites, on the machine nginx runs on, set
# where the certificates are, then: nginx -t && nginx -s reload
map \$http_upgrade \$purrlor_next_connection { default upgrade; "" ""; }

server {
    listen 80;
    server_name $host${trial:+ $trial}${calls:+ $calls};
    return 301 https://\$host\$request_uri;
}

server {
    listen 443 ssl;
    server_name $host;
    ssl_certificate /etc/letsencrypt/live/$host/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/$host/privkey.pem;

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

NGINX
  [ -z "$trial" ] || cat <<NGINX
    # The old Purrlor, to read in, at /old/.
    include purrlor-beside.conf;
NGINX
  cat <<NGINX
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
  [ -z "$trial" ] || cat <<NGINX

# Where it was tried.
server {
    listen 443 ssl;
    server_name $trial;
    ssl_certificate /etc/letsencrypt/live/$trial/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/$trial/privkey.pem;
    return 301 https://$host\$request_uri;
}
NGINX
  [ -z "$calls" ] || cat <<NGINX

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
}
# turn_stream -> nginx's part for the relay's name. It isn't a website, so it can't be among nginx's sites.
turn_stream() {
  local name; name="$(env_get PURRLOR_TURN)"
  cat <<NGINX
# The relay for calls behind nginx, written by setup.sh: docs/server.md, "Strict networks". It goes into nginx.conf itself,
# beside \`http { }\` and not inside it, and needs nginx's stream module (Debian: libnginx-mod-stream, Alpine: nginx-mod-stream).
#
# This is for an address that no site of nginx listens on: put it in place of ADDRESS, and have DNS for $name
# lead there. If all there is is one address, the names have to be told apart first: the same page says how.
stream {
    server {
        listen ADDRESS:443 ssl;
        ssl_certificate /etc/letsencrypt/live/$name/fullchain.pem;
        ssl_certificate_key /etc/letsencrypt/live/$name/privkey.pem;
        proxy_pass $BIND:$(env_get PURRLOR_TURN_TLS);
        # A call is quiet when nobody speaks.
        proxy_timeout 1h;
    }
}
NGINX
}
if [ "$HERE" = no ]; then
  site="$DIR/nginx.conf"
  nginx_site "$(env_get PURRLOR_ORIGIN)" "$([ -z "$TRIAL" ] || [ "$(env_get PURRLOR_ORIGIN)" = "$TRIAL" ] || echo moved)" > "$site"
  chmod 644 "$site"
  echo "  For nginx, $site has all of this: set where the certificates are, and put it on the machine nginx runs on."
  echo "  What's in front has to send $(env_get PURRLOR_ORIGIN) to http://$BIND:$PORT, with:"
  echo "    - X-Forwarded-For set to the visitor's address (nginx: proxy_set_header X-Forwarded-For \$proxy_add_x_forwarded_for;)"
  echo "    - websockets passed on, for /api/v1/live (nginx: proxy_http_version 1.1; and the Upgrade and Connection headers)"
  echo "    - requests of up to 9 MB let through (client_max_body_size 9m;), since files come in parts of 8"
  echo "    - answers under /api/v1/streams/ neither held back nor cached (proxy_buffering off;)"
  ! on calls || echo "  and $(env_get PURRLOR_LIVEKIT) to http://$BIND:$(env_get PURRLOR_LIVEKIT_PORT), websockets too."
  if [ -n "$(env_get PURRLOR_TURN)" ]; then
    turn_stream > "$DIR/turn.conf"
    chmod 644 "$DIR/turn.conf"
    echo "  The relay's name, $(env_get PURRLOR_TURN), isn't a website: $DIR/turn.conf is nginx's part for it."
  fi
else
  calls=""
  ! on calls || calls=" and $(env_get PURRLOR_CALLS_SITE)"
  site="$(env_get PURRLOR_SITE)"
  echo "  Point DNS for ${site:-$DOMAIN}$calls at this machine. Certificates come by themselves."
fi
terms_say
if [ -n "$TRIAL" ]; then
  if [ "$HERE" = no ]; then
    # All that nginx gets on the day of the switch, with this server's names and addresses in it.
    kit="$DIR/switch"
    mkdir -p "$kit"
    chmod 755 "$kit"
    # As it was said before, or as today's has it.
    old_at="$(sed -n 's#.*proxy_pass http://\(.*\):8080;#\1#p' "$kit/beside.conf" 2>/dev/null | head -n1 || true)"
    ask SETUP_OLD_AT "Address at which nginx reaches the machine that the old Purrlor runs on" "${old_at:-${TODAY_AT:-127.0.0.1}}"
    cp "$site" "$kit/trial.conf"
    [ "$(env_get PURRLOR_ORIGIN)" = "$TRIAL" ] || nginx_site "$TRIAL" > "$kit/trial.conf"
    nginx_site "https://$DOMAIN" moved > "$kit/new.conf"
    sed "s#//127\.0\.0\.1:#//$SETUP_OLD_AT:#" "$DIR/old/beside.conf" > "$kit/beside.conf"
    cp "$DIR/old/closing.conf" "$DIR/old/closed.conf" "$DIR/old/closed-app.conf" "$DIR/old/nginx.sh" "$kit/"
    chmod 644 "$kit"/*
    echo "  For the day of the switch, everything nginx needs is in $kit. Copy it to the machine nginx runs on."
  fi
  echo "  Next, docs/switching.md: sudo $NAME import <a backup of the old Purrlor>"
  echo "  Then: sudo $NAME user admin <your name>, and sudo $NAME doctor"
else
  echo "  Then: sudo $NAME doctor"
fi
