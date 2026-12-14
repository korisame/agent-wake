#!/bin/sh
# Opt-in test for one known subscription route. Other provider contracts
# use the isolated, offline tests in hermes_profiles.rs.
set -eu
umask 077
limit=$(sh "$(dirname "$0")/../packaging/timeout.sh")
{ [ "$#" = 2 ] && [ "$1" = --live ]; } || { echo "Usage: sh tests/hermes.sh --live <available-gpt-model>"; exit 2; }
model=$2
case "$model" in *[!A-Za-z0-9._-]*) exit 2;; gpt-?*) :;;*) exit 2;;esac
exe="$HOME/.local/bin/agent-wake"
hm="$HOME/.local/bin/hermes"
"$exe" doctor --service-only --wait 30
[ -x "$hm" ] || { echo 'Missing Hermes CLI' >&2; exit 1; }
scratch=$(mktemp -d "$HOME/Library/Application Support/Agent Wake/hermes-test.XXXXXXXX")
cd "$scratch"
id=''
cleanup() {
  result=$?
  trap - EXIT INT TERM HUP
  if [ -n "$id" ];then
    echo "Inspect test $id before any replay" >&2
  fi
  rm -f "$scratch/usage.json"
  cd ..
  rmdir "$scratch" 2>/dev/null || echo "Inspect residual test workspace $scratch" >&2
  exit "$result"
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP
nonce=$(uuidgen | cut -c1-8)
first=$("$limit" -k 5 180 "$hm" --profile default --safe-mode --provider openai-codex --model "$model" --toolsets todo --usage-file "$scratch/usage.json" -z "Isolated notification test. Do not call tools. Reply now only with READY-$nonce. On each later message consisting of exactly Agent Wake, reply with only the next integer starting at 1.")
[ "$first" = "READY-$nonce" ]
field() { printf '%s' "$1" | plutil -extract "$2" raw -o - -; }
sid=$(plutil -extract session_id raw "$scratch/usage.json")
[ "$(plutil -extract cost_status raw "$scratch/usage.json")" = included ]
[ "$(plutil -extract provider raw "$scratch/usage.json")" = openai-codex ]
case "$sid" in local-*) :;; *) exit 1;;esac
suffix=$(printf '%s' "$sid"|cut -c7-)
case "$suffix" in *[!a-f0-9]*|'') exit 1;; esac
[ "$(printf '%s' "$sid"|wc -c)" -eq 70 ]
"$exe" hermes-check --session "$sid" --hermes-provider openai-codex
arm=$("$exe" watch --target hermes --session "$sid" --hermes-provider openai-codex --until "$(($(date +%s)+2400))" signal "synthetic-$nonce")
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
  saved=$(sqlite3 -readonly "$HOME/.hermes/state.db" "SELECT (SELECT count(*) FROM messages WHERE session_id='$sid' AND active=1 AND role='user' AND content='Agent Wake')=$gen AND (SELECT trim(content) FROM messages WHERE session_id='$sid' AND active=1 AND role='assistant' ORDER BY id DESC LIMIT 1)='$gen'")
  [ "$saved" = 1 ]
  echo "Hermes receipt $gen and numeric answer verified in $(($(date +%s)-start))s"
  if [ "$gen" = 1 ];then arm=$("$exe" rearm "$id" --generation 1);fi
done
"$exe" finish "$id" --generation 2 >/dev/null
if "$exe" show "$id" >/dev/null 2>&1;then echo 'Residual probe' >&2;exit 1;fi
id=''
"$exe" doctor --service-only --wait 30
