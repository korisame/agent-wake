#!/bin/sh
# Install only in the current macOS login domain. Never purge runtime data.
set -eu
umask 077
cd "$(dirname "$0")"
action=${1:-install}
handoff=no
if [ "$action" = upgrade-live ]; then handoff=yes; action=install; fi
case "$action" in install|uninstall) ;; *) echo 'Usage: sh install.sh [install|upgrade-live|uninstall]' >&2; exit 2;; esac
die() { echo "$*" >&2; exit 1; }
bin="${CARGO_TARGET_DIR:-target}/release/agent-wake"
label=local.agent-wake.listener
base="$HOME/Library/Application Support/Agent Wake"
exe="$HOME/.local/bin/agent-wake"
plist="$HOME/Library/LaunchAgents/$label.plist"
scope="gui/$(id -u)"
manifest="$base/install.sha256"
helper="$base/agent-wake-timeout"
{ [ "$(uname)" = Darwin ] && [ "$(id -u)" != 0 ]; } || die 'Run as a macOS login user'
[ "$#" -le 1 ] || die 'Too many arguments'
case "$HOME" in /*) ;; *) die 'Absolute HOME required';; esac
bundled=no
if [ "$action" = install ]; then
  limit=$(sh packaging/timeout.sh)
  case "$limit" in */agent-wake-timeout) bundled=yes;; esac
fi
[ "$action" != install ] || { [ -f "$bin" ] && [ -x "$bin" ] && [ ! -L "$bin" ]; } || die 'Build the release first'
uid=$(id -u)
# Check each parent before creating anything below it. A hash file identifies
# a prior install only inside a user-controlled directory.
managed_dir() {
  path=$1
  [ ! -L "$path" ] || die "Unexpected link at $path"
  if [ ! -e "$path" ]; then mkdir "$path"; fi
  { [ -d "$path" ] && [ "$(stat -f '%u' "$path")" = "$uid" ]; } || die "Unexpected directory at $path"
  perms=$(stat -f '%Lp' "$path")
  [ "$((0$perms & 0022))" -eq 0 ] || die "Writable by others at $path"
  if [ "$2" = private ]; then [ "$perms" = 700 ] || die 'Private state directory required'; fi
}
for p in "$HOME" "$HOME/Library" "$HOME/Library/Application Support" "$HOME/Library/LaunchAgents" "$HOME/.local" "$HOME/.local/bin"; do
  managed_dir "$p" parent
done
for p in "$base" "$base/pending" "$base/results" "$base/quarantine" "$base/codex-outbox"; do managed_dir "$p" private; done
for p in "$exe" "$plist" "$manifest" "$helper"; do
  [ ! -L "$p" ] || die "Unexpected link at $p"
  if [ -e "$p" ]; then
    { [ -f "$p" ] && [ "$(stat -f '%u:%l' "$p")" = "$uid:1" ]; } || die "Unexpected file at $p"
    perms=$(stat -f '%Lp' "$p")
    [ "$((0$perms & 0022))" -eq 0 ] || die "Writable by others at $p"
  fi
done
write_hashes() {
  if [ -f "$helper" ]; then
    shasum -a 256 "$exe" "$plist" "$helper"
  else
    shasum -a 256 "$exe" "$plist"
  fi
}
same_helper() {
  if [ "$bundled" = yes ]; then
    [ -x "$helper" ] && cmp -s "$limit" "$helper"
  else
    [ ! -e "$helper" ]
  fi
}
registered_here() {
  launchctl print "$scope/$label" | sed 's/^[[:space:]]*//' | grep -Fx "program = $exe"
}
wait_for_unload() {
  # bootout can return while the old listener is releasing its client
  # leases. launchd still owns the label until that exit completes.
  remaining=110
  while launchctl print "$scope/$label" >/dev/null 2>&1; do
    [ "$remaining" -gt 0 ] || return 1
    remaining=$((remaining - 1))
    sleep 1
  done
}
mkdir "$base/.maintenance" || die 'Another install or recovery is pending'
stage="$base/.maintenance"
rollback=no
loaded=no
cleanup() {
  result=$?
  trap - EXIT INT TERM HUP
  if [ "$rollback" = yes ]; then
    echo 'Rolling back changes' >&2
    launchctl bootout "$scope/$label" >/dev/null 2>&1 || :
    restore() {
      if [ -f "$stage/$1" ]; then mv -f "$stage/$1" "$2"; else rm -f "$2"; fi
    }
    restore old-exe "$exe"
    restore old-plist "$plist"
    restore old-helper "$helper"
    restore old-manifest "$manifest"
    if [ "$loaded" = yes ]; then
      if ! wait_for_unload || ! launchctl bootstrap "$scope" "$plist"; then
        echo 'Restored files but could not register the previous listener' >&2
        result=1
      fi
    fi
  fi
  rm -f "$stage/new-plist" "$stage/new-exe" "$stage/new-manifest" "$stage/old-plist" "$stage/old-exe" "$stage/old-manifest" "$stage/new-helper" "$stage/old-helper"
  rmdir "$stage"
  exit "$result"
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP
if launchctl print "$scope/$label" >/dev/null 2>&1; then
  loaded=yes
  registered_here >/dev/null || die 'Service path conflict'
fi
if [ -e "$manifest" ]; then
  { [ -f "$exe" ] && [ -f "$plist" ]; } || die 'Incomplete install, inspect before recovery'
  current=$(write_hashes)
  [ "$current" = "$(cat "$manifest")" ] || die 'Local changes detected, preserve and reconcile before updating'
elif [ -e "$helper" ]; then
  die 'Unmanaged time limit helper, inspect before recovery'
elif [ -e "$plist" ] || [ -e "$exe" ] || [ "$loaded" = yes ]; then
  { [ "$action" = install ] && [ "$loaded" = yes ] && [ -f "$exe" ] && [ -f "$plist" ] && [ -n "${AGENT_WAKE_LEGACY_SHA256:-}" ] && [ "$(shasum -a 256 "$exe" | cut -d' ' -f1)" = "$AGENT_WAKE_LEGACY_SHA256" ]; } || die 'Unmanaged install, verify the existing binary first'
elif [ "$action" = uninstall ]; then
  echo 'Already uninstalled'
  exit 0
fi
tmp="$stage/new-plist"
plutil -create xml1 "$tmp"
plutil -insert Label -string "$label" "$tmp"
plutil -insert ProgramArguments -json '[]' "$tmp"
plutil -insert ProgramArguments.0 -string "$exe" "$tmp"
plutil -insert ProgramArguments.1 -string serve "$tmp"
plutil -insert QueueDirectories -json '[]' "$tmp"
plutil -insert QueueDirectories.0 -string "$base/pending" "$tmp"
plutil -insert QueueDirectories.1 -string "$base/codex-outbox" "$tmp"
# A queued event is user-requested work. Use launchd's standard limits so
# a cold start can acknowledge registration even under heavy background I/O.
plutil -insert ProcessType -string Standard "$tmp"
plutil -insert ExitTimeOut -integer 105 "$tmp"
plutil -insert ThrottleInterval -integer 2 "$tmp"
plutil -insert EnvironmentVariables -json '{}' "$tmp"
plutil -insert EnvironmentVariables.PATH -string "$HOME/.local/bin:$HOME/.cargo/bin:$HOME/.npm-global/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin" "$tmp"
plutil -lint "$tmp"
if [ -e "$plist" ] && { [ ! -e "$manifest" ] || [ "$handoff" = yes ]; }; then
  # Accept the exact current and earlier managed configurations.
  if ! cmp -s "$tmp" "$plist"; then
    plutil -remove QueueDirectories.1 "$tmp"
    if ! cmp -s "$tmp" "$plist"; then
      plutil -replace ProcessType -string Background "$tmp"
      cmp -s "$tmp" "$plist" || die 'Unexpected launch configuration'
      plutil -replace ProcessType -string Standard "$tmp"
    fi
    plutil -insert QueueDirectories.1 -string "$base/codex-outbox" "$tmp"
  fi
fi
if [ "$action" = install ] && [ "$loaded" = yes ] && [ -e "$manifest" ] && cmp -s "$exe" "$bin" && cmp -s "$tmp" "$plist" && same_helper; then
  echo 'Already installed'
  echo 'For the optional macOS app with a local 100-entry archive, run sh packaging/dashboard.sh install.'
  echo 'For optional skill links, run sh packaging/skill.sh agents plan --table or substitute codex, agy, claude or hermes.'
  exit 0
fi
if [ "$handoff" = yes ];then
  if [ "$loaded" != yes ] || [ ! -f "$manifest" ]; then
    die 'Live handoff needs a registered managed service'
  fi
  "$bin" prepare-upgrade
else
  pending=$(ls -Aq "$base/pending") || die 'Cannot inspect active waits'
  outbox=$(ls -Aq "$base/codex-outbox") || die 'Cannot inspect pending deliveries'
  if [ -n "$pending" ] || [ -n "$outbox" ]; then
    die 'Active waits or undelivered results, defer update or use upgrade-live'
  fi
fi
if [ "$loaded" = yes ] && [ "$handoff" = no ]; then
  if launchctl print "$scope/$label" | grep -Eq '^[[:space:]]*pid = [0-9]'; then die 'Service still in use'; fi
fi
if [ -e "$exe" ]; then cp -p "$exe" "$stage/old-exe"; fi
if [ -e "$plist" ]; then cp -p "$plist" "$stage/old-plist"; fi
if [ -e "$manifest" ]; then cp -p "$manifest" "$stage/old-manifest"; fi
if [ -e "$helper" ]; then cp -p "$helper" "$stage/old-helper"; fi
if [ "$bundled" = yes ]; then install -m 700 "$limit" "$stage/new-helper"; fi
if [ "$action" = install ]; then install -m 700 "$bin" "$stage/new-exe"; fi
if [ "$loaded" = yes ]; then launchctl bootout "$scope/$label"; fi
rollback=yes
if [ "$loaded" = yes ]; then wait_for_unload || die 'Previous listener still registered'; fi
if [ "$handoff" = yes ];then
  # The old observer processes may still record arrivals but cannot dispatch.
  # Take the service lock once before replacing the listener.
  "$limit" -k 2 20 "$bin" prepare-upgrade --stopped
fi
if [ "$action" = install ]; then
  mv -f "$stage/new-exe" "$exe"
  mv -f "$tmp" "$plist"
  if [ "$bundled" = yes ]; then
    mv -f "$stage/new-helper" "$helper"
  elif [ -e "$stage/old-helper" ]; then
    rm "$helper"
  fi
  write_hashes > "$stage/new-manifest"
  mv -f "$stage/new-manifest" "$manifest"
  if [ "$handoff" = yes ];then "$limit" -k 3 35 "$exe" recover --handoff;fi
  launchctl bootstrap "$scope" "$plist"
  registered_here
  "$exe" --version
  if [ ! -e "$base/evolution.json" ]; then
    if [ "$handoff" = no ] && [ "${AGENT_WAKE_NONINTERACTIVE:-0}" != 1 ] && [ -t 0 ] && [ -t 1 ]; then
      printf '%s\n' \
        'When an agent hits a gap Agent Wake does not yet handle, how should it proceed?' \
        '  [1] ask  - ask once per gap before proposing a fix (default)' \
        '  [2] auto - apply safe local reversible fixes without asking (never public pushes/TCC/auth)' \
        '  [3] off  - do not propose or apply improvements'
      printf 'Choice [1/2/3, default 1]: '
      evo_choice=''
      IFS= read -r evo_choice || :
      case "$evo_choice" in
        2|auto|AUTO) "$exe" evolution set auto >/dev/null ;;
        3|off|OFF) "$exe" evolution set off >/dev/null ;;
        *) "$exe" evolution set ask >/dev/null ;;
      esac
    else
      echo 'Evolution preference: ask (default). Change with: agent-wake evolution set ask|auto|off'
    fi
  fi
  echo 'For the optional macOS app with a local 100-entry archive, run sh packaging/dashboard.sh install.'
  echo 'For optional skill links, run sh packaging/skill.sh agents plan --table or substitute codex, agy, claude or hermes.'
else
  rm -f "$exe" "$plist" "$manifest" "$helper"
  if launchctl print "$scope/$label" >/dev/null 2>&1; then die 'Service still registered'; fi
  echo 'Uninstalled. Private state retained.'
fi
rollback=no
