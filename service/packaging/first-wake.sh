#!/bin/sh
# A real, disposable event. No login item, model, saved watch or app access.
set -eu
umask 077
cd "$(dirname "$0")/.."
if [ "$#" -eq 0 ]; then
  cargo build --locked --release
elif [ "$#" -ne 1 ] || [ "$1" != --built ]; then
  echo 'Usage: sh packaging/first-wake.sh [--built]' >&2
  exit 2
fi
aw="${CARGO_TARGET_DIR:-target}/release/agent-wake"
[ -x "$aw" ] || { echo 'Build the CLI in service/ first.' >&2; exit 1; }
demo=$(mktemp -d "${TMPDIR:-/tmp}/agent-wake-demo.XXXXXXXX")
cleanup() {
  rm -f "$demo/events" "$demo/inbox/Demo.csv.part" "$demo/inbox/Demo.csv"
  rmdir "$demo/inbox" "$demo"
}
trap cleanup EXIT
trap 'exit 130' HUP INT TERM
mkdir "$demo/inbox"
mkfifo "$demo/events"

# Wait until the reader is ready. Publishing too early sets a baseline
# instead of demonstrating an event. The child also exits if this script dies.
"$aw" listen --parent-pid "$$" --ready --timeout 30s arrival "$demo/inbox" \
  --extension csv --bytes 8 --quiet-ms 250 >"$demo/events" &
reader=$!
exec 3<"$demo/events"
IFS= read -r ready <&3
[ "$(printf '%s' "$ready" | plutil -extract state raw -o - -)" = listening ]
printf '%s\n' "$ready"

printf 'value\n7\n' >"$demo/inbox/Demo.csv.part"
mv "$demo/inbox/Demo.csv.part" "$demo/inbox/Demo.csv"
IFS= read -r result <&3
wait "$reader"
exec 3<&-
[ "$(printf '%s' "$result" | plutil -extract state raw -o - -)" = matched ]
printf '%s\n' "$result"
