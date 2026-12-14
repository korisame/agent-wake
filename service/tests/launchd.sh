#!/bin/sh
# Opt-in macOS integration test. Register a disposable, uniquely named job
# outside the login directories. Never unload or restart a user's listener.
set -eu
{ [ "$#" = 1 ] && [ "$1" = --live ]; } || { echo 'Usage: sh tests/launchd.sh --live' >&2; exit 2; }
umask 077
limit=$(sh "$(dirname "$0")/../packaging/timeout.sh")
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
die() { echo "$*" >&2; exit 1; }
uid=$(id -u)
[ "$uid" -ne 0 ] || die 'Run from a regular macOS login'
scope=gui/$uid
launchctl print "$scope" >/dev/null || die 'Missing GUI login'
bin=${CARGO_TARGET_DIR:-target}/release/agent-wake
{ [ -f "$bin" ] && [ -x "$bin" ] && [ ! -L "$bin" ]; } || die 'Build the release first'
tag=$(uuidgen | tr '[:upper:]' '[:lower:]')
[ -n "$tag" ] || die 'Unique test label required'
label=local.agent-wake.recovery-test.$tag
job=$scope/$label
if launchctl print "$job" >/dev/null 2>&1; then die 'Unexpected existing job'; fi
dir=$(mktemp -d "$HOME/Library/Caches/agent-wake-recovery.XXXXXXXX")
identity=$(stat -f '%d:%i' "$dir")
plist=$dir/$label.plist
home="$dir/Test login"
base="$home/Library/Application Support/Agent Wake"
exe="$home/.local/bin/agent-wake"
registered=no
detach() {
  launchctl bootout "$job" || return 1
  if launchctl print "$job" >/dev/null 2>&1; then return 1; fi
  registered=no
}
cleanup() {
  result=$?
  trap - EXIT INT TERM HUP
  if [ "$registered" = yes ] && ! detach; then
    echo "Inspect $job and $dir. Test cleanup was not confirmed." >&2
    exit 1
  fi
  { [ -d "$dir" ] && [ ! -L "$dir" ] && [ "$(stat -f '%d:%i' "$dir")" = "$identity" ]; } ||
    die 'Test directory changed'
  rm -rf "$dir"
  exit "$result"
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP
mkdir -p "$home/.local/bin"
install -m 700 "$bin" "$exe"
cmp "$bin" "$exe"
aw() {
  (cd "$home" && env -i HOME="$home" PATH="$PATH" "$limit" -k 2 28 "$exe" "$@")
}
aw list --all >"$dir/empty"
{ [ ! -s "$dir/empty" ] && [ -d "$base/pending" ]; } || die 'Private home unavailable'
plutil -create xml1 "$plist"
plutil -insert Label -string "$label" "$plist"
plutil -insert ProgramArguments -json '[]' "$plist"
plutil -insert ProgramArguments.0 -string "$exe" "$plist"
plutil -insert ProgramArguments.1 -string serve "$plist"
plutil -insert QueueDirectories -json '[]' "$plist"
plutil -insert QueueDirectories.0 -string "$base/pending" "$plist"
plutil -insert ProcessType -string Standard "$plist"
plutil -insert ThrottleInterval -integer 2 "$plist"
plutil -insert EnvironmentVariables -json '{}' "$plist"
plutil -insert EnvironmentVariables.HOME -string "$home" "$plist"
plutil -insert EnvironmentVariables.PATH -string "$PATH" "$plist"
plutil -insert StandardErrorPath -string "$dir/listener.err" "$plist"
attach() {
  launchctl bootstrap "$scope" "$plist"
  registered=yes
  launchctl print "$job" >"$dir/registration"
  sed 's/^[[:space:]]*//' "$dir/registration" >"$dir/fields"
  grep -Fx "program = $exe" "$dir/fields" >/dev/null || die 'Wrong listener'
  grep -Fx "HOME => $home" "$dir/fields" >/dev/null || die 'Wrong test home'
}
listener() {
  jq -er 'select(.parent==1 and .pid>1) | .pid' "$base/listener.json"
}
deadline=$(($(date +%s)+360))
arm() {
  aw watch --target wait --until "$deadline" "$@" >"$dir/arm"
  jq -er 'select(.state=="armed" and .generation==1 and .worker>1)|.id' "$dir/arm"
}
attach
anchor=$(arm signal "test-$tag")
first=$(listener)
arrival=$(arm file "$home/output")
download=$(aw watch --target wait --until "$deadline" --stop-after 1 artifact "$home/archive" --bytes 8 --quiet-ms 100 | jq -er 'select(.state=="armed" and .last_generation)|.id')
startup=$(arm file "$base/listener.json")
[ "$first" = "$(listener)" ]
detach
printf '%s\n' 'offline arrival' > "$home/output"
printf 'complete' > "$home/archive"
attach
aw await "$download" --generation 1 --timeout 20 --finish > "$dir/download"
jq -e '.state=="matched" and .finished==true' "$dir/download" >/dev/null
printf 'replaced' > "$home/archive"
aw await-set --mode all --timeout 20 "$arrival@1" "$startup@1" > "$dir/offline"
jq -e '.state=="matched" and (.items|length)==2 and all(.items[]; .generation==1 and .state=="matched")' "$dir/offline" >/dev/null
second=$(listener)
[ "$first" != "$second" ] || die 'No new listener'
echo 'Cold start and offline file recovery verified'
aw rearm "$arrival" --generation 1 > "$dir/rearm"
aw rearm "$startup" --generation 1 >> "$dir/rearm"
jq -se 'length==2 and all(.[]; .generation==2 and .state=="armed")' "$dir/rearm" >/dev/null
launchctl kill SIGTERM "$job"
aw await "$startup" --generation 2 --timeout 20 > "$dir/restarted"
third=$(listener)
[ "$second" != "$third" ] || die 'No automatic restart'
aw stop "$download" --generation 1 | jq -e '.state=="absent"' >/dev/null
echo 'Completed download stayed closed through file replacement and restart'
aw await-set --mode any --timeout 0 "$arrival@2" "$startup@2" > "$dir/partial"
jq -e '.state=="matched" and .items[0].state=="pending" and .items[1].state=="matched"' "$dir/partial" >/dev/null
printf '%s\n' 'new arrival' > "$home/temp"
mv "$home/temp" "$home/output"
aw emit "$anchor" --generation 1 --ending completed >/dev/null
aw await-set --mode all --timeout 20 "$arrival@2" "$startup@2" "$anchor@1" > "$dir/complete"
jq -e '.state=="matched" and (.items|length)==3 and .items[2].ending=="completed"' "$dir/complete" >/dev/null
aw finish "$arrival" --generation 2 >/dev/null
aw finish "$startup" --generation 2 >/dev/null
aw finish "$anchor" --generation 1 >/dev/null
aw list --all > "$dir/remaining"
[ ! -s "$dir/remaining" ] || die 'Unexpected remaining registrations'
detach
[ ! -s "$dir/listener.err" ] || die 'Unexpected listener errors'
echo 'Automatic launchd restart, retained generations, two group results and job removal verified'
