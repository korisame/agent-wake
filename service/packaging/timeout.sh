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
# The loop temporarily replaces stdin. Execute only after it is restored.
if [ -n "$resolved" ]; then
  if [ "$#" -gt 0 ]; then exec "$resolved" "$@"; fi
  printf '%s\n' "$resolved"
  exit 0
fi
echo 'Missing trusted timeout. On macOS without /usr/bin/timeout run brew install coreutils.' >&2
exit 1
