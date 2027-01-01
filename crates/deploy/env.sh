# How .env is read and written, by setup.sh and purrlor. It holds every secret of the server.
# Whoever reads this has said which file, in ENV_FILE, and has `die`.
# shellcheck shell=bash

# env_get KEY -> what .env says, or nothing.
env_get() { [ -f "$ENV_FILE" ] || return 0; sed -n "s/^$1=//p" "$ENV_FILE" | tail -n1; }

# env_put TEXT -> that is .env from now on. It is written beside it and takes its place in one step, so that a full disk
# or a power cut leaves the one before.
env_put() {
  local file new
  file="$(readlink -f "$ENV_FILE")"
  # Nobody else can read what mktemp makes.
  new="$(mktemp "$file.XXXXXX")" || die "Couldn't write beside $file. Nothing in it was changed."
  if printf '%s\n' "$1" > "$new" && { [ ! -f "$file" ] || chown "$(stat -c %u:%g "$file")" "$new"; }; then
    sync "$new" 2>/dev/null || true
    mv -f "$new" "$file" && return 0
  fi
  rm -f "${new:?}"
  die "Couldn't write $file (is the disk full? 'df -h $(dirname "$file")'). It is as it was."
}

env_set() {
  local rest
  # It answers 1 when nothing is left.
  rest="$(grep -v "^$1=" "$ENV_FILE")" || [ $? -eq 1 ] || die "Couldn't read $ENV_FILE."
  env_put "${rest:+$rest
}$1=$2"
}
