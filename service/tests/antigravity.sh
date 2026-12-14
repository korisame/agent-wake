#!/bin/sh
# Opt-in live integration. Uses the signed-in CLI and runs three model turns.
# Never use an existing work conversation. Never loosen sandbox settings.
set -eu
umask 077
limit=$(sh "$(dirname "$0")/../packaging/timeout.sh")
[ "${1:-}" = --live ] || { echo 'Run with --live to use the signed-in Antigravity account (three model turns)'; exit 2; }
model=${2:-}
case "$model" in -*|*[!A-Za-z0-9._-]*) echo 'Invalid model ID';exit 2;;esac
exe="$HOME/.local/bin/agent-wake"
agy="$HOME/.local/bin/agy"
"$exe" doctor --service-only --wait 30
[ -x "$agy" ] || { echo 'Missing Antigravity CLI' >&2; exit 1; }
scratch=$(mktemp -d "$HOME/Library/Application Support/Agent Wake/agy-test.XXXXXXXX")
cd "$scratch"
id=''
cleanup() {
  code=$?
  trap - EXIT INT TERM HUP
  if [ -n "$id" ];then
    echo "Inspect test $id and its conversation before manual cleanup. No automatic replay." >&2
  fi
  cd ..
  rmdir "$scratch" 2>/dev/null || echo "Inspect residual test workspace $scratch" >&2
  exit "$code"
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP
nonce=$(uuidgen)
set --
if [ -n "$model" ]; then set -- --model "$model"; fi
first=$("$limit" -k 5 240 "$agy" "$@" --settings '{"useG1Credits":false}' --sandbox --disable-slash-commands --print "Isolated Agent Wake synthetic test. Reply with exactly READY-$nonce. Later, only read the test event and save its private receipt with action SEEN using native file tools in its added directory. Never run commands, contact anyone or take any external action." --print-timeout 3m --output-format json)
field() { printf '%s' "$1" | plutil -extract "$2" raw -o - -; }
[ "$(field "$first" status)" = SUCCESS ]
[ "$(field "$first" response)" = "READY-$nonce" ]
sid=$(field "$first" conversation_id)
echo "Dedicated test conversation $sid"
set --
if [ -n "$model" ]; then set -- --agy-model "$model"; fi
arm=$("$exe" watch --target agy --session "$sid" "$@" --until "$(($(date +%s)+2400))" signal "synthetic-$nonce")
id=$(field "$arm" id)
for gen in 1 2;do
  [ "$(field "$arm" generation)" = "$gen" ]
  [ "$(field "$arm" session)" = "$sid" ]
  [ "$(field "$arm" state)" = armed ]
  if [ "$gen" = 2 ];then
    if "$exe" emit "$id" --generation 1 > /dev/null 2>&1;then echo 'Stale signal accepted' >&2; exit 1; fi
  fi
  start=$(date +%s)
  "$exe" emit "$id" --generation "$gen" >/dev/null
  "$exe" emit "$id" --generation "$gen" >/dev/null
  receipt=$("$exe" await "$id" --timeout 920)
  [ "$(field "$receipt" state)" = resumed ]
  [ "$(field "$receipt" session)" = "$sid" ]
  [ "$(field "$receipt" generation)" = "$gen" ]
  echo "Receipt $gen confirmed in $(($(date +%s)-start))s"
  if [ "$gen" = 1 ];then arm=$("$exe" rearm "$id" --generation 1);fi
done
"$exe" finish "$id" --generation 2
if "$exe" show "$id" > /dev/null 2>&1;then echo 'Residual probe' >&2;exit 1;fi
id=''
"$exe" doctor --service-only --wait 30
