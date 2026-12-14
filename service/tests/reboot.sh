#!/bin/sh
# Manual acceptance test. No reboot, scheduling, launchd changes or model calls.
# Only local one-shot waits. Verify after the next actual reboot and login.
set -eu
umask 077
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
base="$HOME/Library/Application Support/Agent Wake"
exe="$HOME/.local/bin/agent-wake"
root="$base/reboot-check"
listener="$base/listener.json"
die() { echo "$*" >&2; exit 1; }
get() { plutil -extract "$2" raw -o - "$1"; }
boot() { sysctl -n kern.bootsessionuuid | tr '[:upper:]' '[:lower:]'; }
valid() { printf '%s\n' "$1" | grep -Eq '^[0-9a-f]{8}-([0-9a-f]{4}-){3}[0-9a-f]{12}$'; }
{ [ -x "$exe" ] && [ -d "$base" ] && [ ! -L "$base" ] && [ ! -L "$root" ]; } || die 'Check installation and state directory'
[ "$(stat -f '%Lp:%u' "$base")" = "700:$(id -u)" ] || die 'Private state required'
session=$(boot)
valid "$session" || die 'Cannot identify current boot'
case "${1:-}" in
 prepare)
  "$exe" doctor
  mkdir "$root" || die "Existing test at $root. Verify or clean it first."
  echo "$session" >"$root/boot"
  tag=$(uuidgen | tr '[:upper:]' '[:lower:]')
  echo "$tag" > "$root/tag"
  date +%s >"$root/epoch"
  shasum -a 256 "$exe" "$HOME/Library/LaunchAgents/local.agent-wake.listener.plist" >"$root/install"
  cd "$root"
  until=$(($(date +%s)+86400))
  # An anchor ensures listener.json exists even on an otherwise idle machine.
  "$exe" watch --target wait --until "$until" signal "after-$tag" >after.json
  [ "$(get after.json state)" = armed ]
  { [ "$(get "$listener" boot)" = "$session" ] && [ "$(get "$listener" parent)" = 1 ]; } || die 'Missing login service'
  cp "$listener" before-listener.json
  "$exe" watch --target wait --until "$until" file "$listener" >startup.json
  [ "$(get startup.json state)" = armed ]
  "$exe" watch --target wait --until "$until" signal "before-$tag" >before.json
  id=$(get before.json id)
  "$exe" emit "$id" --generation 1 >/dev/null
  "$exe" await "$id" --timeout 20 >/dev/null
  "$exe" show "$id" >retained.json
  [ "$(get retained.json phase)" = matched ]
  "$exe" doctor >before-health.json
  echo 'Ready. Save work and restart normally. Sign in, then run sh tests/reboot.sh verify.'
  exit 0;;
 verify|clean) ;;
 *) die 'Usage: sh tests/reboot.sh prepare|verify|clean';;
esac
{ [ -d "$root" ] && [ "$(stat -f '%Lp:%u' "$root")" = "700:$(id -u)" ]; } || die 'No private test in progress'
cd "$root"
tag=$(cat tag)
valid "$tag" || die 'Invalid test marker'
# Only operate on the exact locally generated waits. Never use a saved ID alone.
owned() {
  id=$(get "$1.json" id) || return 1
  valid "$id" || die 'Invalid probe ID'
  [ -f "$base/pending/$id" ] || [ -f "$base/results/$id" ] || return 1
  "$exe" show "$id" >current.json
  { [ "$(get current.json generation)" = 1 ] && [ "$(get current.json target)" = wait ] &&
    [ "$(get current.json cwd)" = "$root" ]; } || die 'Unexpected probe owner'
  if [ "$1" = startup ]; then
    { [ "$(get current.json source.kind)" = file ] && [ "$(get current.json source.path)" = "$listener" ]; } || die 'Unexpected probe path'
  else
    { [ "$(get current.json source.kind)" = signal ] && [ "$(get current.json source.name)" = "$1-$tag" ]; } || die 'Unexpected probe name'
  fi
}
if [ "$1" = clean ];then
  for probe in startup before after;do
    if [ -s "$probe.json" ] && owned "$probe"; then
      "$exe" cancel "$id" --generation 1 >/dev/null
      { [ ! -f "$base/pending/$id" ] && [ ! -f "$base/results/$id" ]; } || die 'Removal failed'
    fi
  done
  rm -f -- tag epoch install boot startup.json before.json after.json before-listener.json retained.json before-health.json after-health.json current.json
  cd "$base"
  rmdir "$root"
  echo 'Probes removed'
  exit 0
fi
before=$(cat boot)
{ valid "$before" && [ "$session" != "$before" ]; } || die 'Same boot. A service restart or logout does not qualify.'
[ "$(get before-listener.json boot)" = "$before" ]
shasum -a 256 -c install >/dev/null || die 'Installation changed during test'
"$exe" doctor >after-health.json || { cat after-health.json; die 'Readiness not confirmed. Inspect before any recovery.'; }
{ [ "$(get "$listener" boot)" = "$session" ] && [ "$(get "$listener" parent)" = 1 ]; } || die 'No launchd evidence for new boot'
pid=$(get "$listener" pid)
[ "$(get "$listener" started)" -ge "$(cat epoch)" ] || die 'Stale listener'
owned before || die 'Missing pre-restart event'
cmp -s retained.json current.json || die 'Previously matched event changed'
owned startup || die 'Missing startup event'
{ [ "$(get current.json phase)" = matched ] && [ "$(get current.json runtime.boot)" = "$session" ] &&
  [ "$(get current.json worker)" = "$pid" ] && [ "$(get current.json runtime.restored)" -gt 0 ]; } || die 'The listener file was not matched by this boot'
owned after || die 'Missing restored signal'
{ [ "$(get current.json runtime.boot)" = "$session" ] && [ "$(get current.json runtime.restored)" -gt 0 ] &&
  [ "$(get current.json worker)" = "$pid" ]; } || die 'The pre-existing wait did not recover'
"$exe" emit "$id" --generation 1 >/dev/null
"$exe" emit "$id" --generation 1 >/dev/null
"$exe" await "$id" --timeout 20 >/dev/null
{ owned after && [ "$(get current.json phase)" = matched ]; } || die 'Post-login delivery not confirmed'
echo 'PASS: different boot, launchd, retained event, startup file, restored signal and duplicate emit. Run sh tests/reboot.sh clean.'
