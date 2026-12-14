#!/bin/sh
# Print the absolute timeout command, or run it. Never search the user's PATH.
set -eu
uid=$(/usr/bin/id -u)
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
  if [ "$#" -gt 0 ]; then exec "$actual" "$@"; fi
  printf '%s\n' "$actual"
  exit 0
done < "$(/usr/bin/dirname "$0")/timeouts.txt"
echo 'Missing trusted timeout. On macOS without /usr/bin/timeout run brew install coreutils.' >&2
exit 1
