#!/bin/sh
# Print the absolute timeout command, or run it. Never search the user's PATH.
set -eu
uid=$(/usr/bin/id -u)
resolved=
while IFS= read -r file; do
  { [ -f "$file" ] && [ -x "$file" ]; } || continue
  actual=$(/bin/realpath "$file") || continue
  case "$actual" in
    /usr/bin/timeout|/opt/homebrew/Cellar/coreutils/*/bin/gtimeout|/usr/local/Cellar/coreutils/*/bin/gtimeout) ;;
    *) continue ;;
  esac
  owner=$(/usr/bin/stat -f %u "$actual")
  [ "$owner" = 0 ] || [ "$owner" = "$uid" ] || continue
  permissions=$(/usr/bin/stat -f %Lp "$actual")
  [ "$((0$permissions & 0022))" -eq 0 ] || continue
  resolved=$actual
  break
done < "$(/usr/bin/dirname "$0")/timeouts.txt"
# Older Macs may have neither command. The release directory is the same
# trusted build output as the CLI. Never resolve the fallback via PATH.
if [ -z "$resolved" ]; then
  root=$(CDPATH='' cd -P "$(/usr/bin/dirname "$0")/.." && pwd)
  build=${CARGO_TARGET_DIR:-"$root/target"}
  case "$build" in /*) ;; *) build="$root/$build";; esac
  dir=$(/bin/realpath "$build/release") || exit 1
  file="$dir/agent-wake-timeout"
  for path in "$dir" "$file"; do
    { [ ! -L "$path" ] && [ -x "$path" ] && [ "$(/usr/bin/stat -f %u "$path")" = "$uid" ]; } ||
      { echo 'Build the full release in a trusted directory first.' >&2; exit 1; }
    permissions=$(/usr/bin/stat -f %Lp "$path")
    [ "$((0$permissions & 0022))" -eq 0 ] || { echo 'Unsafe build directory or time limit helper.' >&2; exit 1; }
  done
  [ -f "$file" ] && resolved=$file
fi
# The loop temporarily replaces stdin. Execute only after it is restored.
if [ -n "$resolved" ]; then
  if [ "$#" -gt 0 ]; then exec "$resolved" "$@"; fi
  printf '%s\n' "$resolved"
  exit 0
fi
echo 'Missing trusted time limit helper. Run cargo build --release --locked.' >&2
exit 1
