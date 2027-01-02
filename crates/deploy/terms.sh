# The server's own Terms of Service, custom/terms.html: read by setup.sh, purrlor and import.sh, so it is plain sh.
# Git ignores that folder, so an update never touches it. docs/server.md, "Your Terms of Service".
# Whoever reads this has said where it lies, in DIR.
# shellcheck shell=sh
CUSTOM_DIR="${PURRLOR_CUSTOM_DIR:-$DIR/custom}"
TERMS="$CUSTOM_DIR/terms.html"
# The ones that came from the Purrlor before this one, as they were.
TERMS_CAME="$CUSTOM_DIR/terms.old.html"

# terms_in FILE -> FILE is the server's terms. The server reads them as a user of its own, whatever the umask is here.
terms_in() {
  mkdir -p "$CUSTOM_DIR" && chmod 755 "$CUSTOM_DIR" && cp "$1" "$TERMS.new" && chmod 644 "$TERMS.new" && mv "$TERMS.new" "$TERMS"
}

# A copy of the sample to write one's own in, unless there is something already.
terms_ready() { [ -f "$TERMS" ] || terms_in "$DIR/terms.html"; }

# Whether FILE (the server's own, without one) is still the sample, of this Purrlor or the one before it: they say so.
terms_sample() { grep -q 'still using the sample terms' "${1:-$TERMS}" 2>/dev/null; }

terms_say() {
  if [ ! -f "$TERMS" ] || terms_sample; then
    echo "  Your Terms of Service are still the sample, which people see when they sign up. Write your own in"
    echo "  $TERMS. They show as soon as you save them, and updates leave them alone."
  else
    echo "  ok   your own Terms of Service ($TERMS)"
  fi
}

# terms_bring FILE -> takes over the terms of the Purrlor before this one. Never in place of what was written here since.
terms_bring() {
  if [ ! -f "$1" ]; then
    echo "  The backup has no Terms of Service."
  elif terms_sample "$1"; then
    echo "  The Terms of Service there were still the sample, so they stay behind."
  elif [ -f "$TERMS" ] && ! terms_sample && ! cmp -s "$TERMS" "$TERMS_CAME"; then
    echo "  You have written Terms of Service here already ($TERMS), so the old ones stay behind."
    return 0
  else
    terms_in "$1" && cp "$1" "$TERMS_CAME" || return 1
    echo "  Your Terms of Service came along: $TERMS"
    echo "  Read them again. They are about the old Purrlor, and this one encrypts and keeps other things:"
    echo "  $DIR/terms.html, the sample, says what."
    return 0
  fi
  terms_ready || return 1
  terms_say
}
