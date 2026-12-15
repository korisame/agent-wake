#!/bin/sh
# Optional per-user app. No LaunchAgent, login item, network or TCC changes.
set -eu
umask 077
cd "$(dirname "$0")/.."
die() { echo "$*" >&2; exit 1; }
uid=$(id -u)
{ [ "$(uname)" = Darwin ] && [ "$uid" != 0 ]; } || die 'Run as a macOS login user'
case "$HOME" in /*) ;; *) die 'Absolute HOME required';; esac
action=${1:-install}
case "$action" in install|uninstall) ;; *) die 'Use install or uninstall';; esac
apps="$HOME/Applications"
app="$apps/Agent Wake.app"
root="$HOME/Library/Application Support/Agent Wake"
cli="$HOME/.local/bin/agent-wake"
manifest="$root/dashboard.sha256"
lock="$root/.dashboard-installing"
id=local.agent-wake.dashboard

check_owned() {
  [ ! -L "$1" ] || die "Unexpected link at $1"
  if [ -e "$1" ];then
    [ "$(stat -f '%u' "$1")" = "$uid" ] || die "Wrong owner at $1"
    mode=$(stat -f '%Lp' "$1")
    [ "$((0$mode & 0022))" -eq 0 ] || die "Writable by others at $1"
  fi
}
check_private_file() {
  check_owned "$1"
  { [ -f "$1" ] && [ "$(stat -f '%l' "$1")" = 1 ]; } || die "Expected one regular file at $1"
}
for d in "$HOME" "$HOME/Library" "$HOME/Library/Application Support" "$root" \
    "$HOME/.local" "$HOME/.local/bin" "$apps" "$app" "$manifest" "$cli";do check_owned "$d";done
{ [ -d "$root" ] && [ "$(stat -f '%Lp' "$root")" = 700 ]; } || die 'Install the CLI first'
[ "$#" -le 1 ] || die 'Usage: sh packaging/dashboard.sh install|uninstall'

cli_ready() {
  check_private_file "$cli"
  check_private_file "$root/install.sha256"
  [ "$(stat -f '%z' "$root/install.sha256")" -le 8192 ] || die 'Invalid CLI manifest'
  [ "$(sed -n '1p' "$root/install.sha256")" = "$(shasum -a 256 "$cli")" ] || die 'Modified CLI'
  [ ! -e "$root/.maintenance" ] || die 'Wait for service maintenance'
  "$cli" dashboard --help >/dev/null || die 'Install an Agent Wake CLI with dashboard support'
  "$cli" listen --help | grep -q -- '--parent-pid' || die 'Update the CLI before installing the dashboard'
}

# Check the complete layout, not just a bundle identifier or the executable.
# Never replace an unknown or modified application, even if it is signed.
receipt() (
  cd "$1"
  export LC_ALL=C
  set -- Contents/Info.plist 'Contents/MacOS/Agent Wake' \
    Contents/Resources/AgentWake.icns Contents/_CodeSignature/CodeResources
  for file in Contents/Resources/*.lproj/Localizable.strings;do
    if [ -f "$file" ];then set -- "$@" "$file";fi
  done
  shasum -a 256 "$@"
)
# Check all language resources in one stat call per validation. Check every
# parent first, so even a link to a valid signed table is never followed.
check_tables() (
  cd "$1/Contents/Resources" || die 'Cannot inspect dashboard resources'
  set --
  for directory in ./*.lproj;do
    [ ! -L "$directory" ] || die 'Unexpected link in app resources'
    [ -e "$directory" ] || continue
    [ -d "$directory" ] || die 'Expected a localization directory'
    file="$directory/Localizable.strings"
    { [ ! -L "$file" ] && [ -f "$file" ]; } || die 'Expected a language table'
    set -- "$@" "$directory" "$file"
  done
  if [ "$#" -gt 0 ];then
    metadata=$(stat -f '%u %Lp %l' "$@") || die 'Missing language resource'
    n=0
    while read -r owner mode links;do
      if [ "$owner" != "$uid" ] || [ "$((0$mode & 0022))" -ne 0 ];then
        die 'Unsafe language resource'
      fi
      n=$((n+1))
      if [ "$((n%2))" = 0 ];then [ "$links" = 1 ] || die 'Linked language table';fi
    done <<EOF
$metadata
EOF
    [ "$n" = "$#" ] || die 'Incomplete language resources'
  fi
  echo "$#"
)
validate() {
  check_private_file "$2"
  [ "$(stat -f '%z' "$2")" -le 8192 ] || die 'Invalid app receipt'
  for path in "$1" "$1/Contents" "$1/Contents/MacOS" "$1/Contents/Resources" "$1/Contents/_CodeSignature";do
    check_owned "$path"
    [ -d "$path" ] || die 'Incomplete dashboard bundle'
  done
  for path in "$1/Contents/Info.plist" "$1/Contents/MacOS/Agent Wake" \
    "$1/Contents/Resources/AgentWake.icns" "$1/Contents/_CodeSignature/CodeResources";do
    check_private_file "$path"
  done
  # Older receipts cover eight entries. Each native localization adds exactly
  # one owned directory and table. Do not accept extra files in either layout.
  resources=$(check_tables "$1") || die 'Check the dashboard language files'
  [ "$(find "$1" -mindepth 1 -print | wc -l)" -eq "$((8+resources))" ] || die 'Preserving unexpected app content'
  [ "$(plutil -extract CFBundleIdentifier raw -o - "$1/Contents/Info.plist")" = "$id" ] || die 'Wrong app'
  [ "$(receipt "$1")" = "$(cat "$2")" ] || die 'Dashboard modified, preserve and reconcile first'
  codesign --verify --strict "$1"
}
verify_old() {
  check_owned "$app"
  check_owned "$manifest"
  if [ -e "$app" ] || [ -e "$manifest" ];then
    validate "$app" "$manifest"
    processes=$(ps -axww -o comm=)
    if printf '%s\n' "$processes" | grep -Fx "$app/Contents/MacOS/Agent Wake" >/dev/null;then
      die 'Quit the Agent Wake dashboard before changing it. Watches will continue.'
    fi
  fi
}
if [ "$action" = uninstall ] && [ ! -e "$app" ] && [ ! -e "$manifest" ];then
  echo 'Dashboard already uninstalled'
  exit 0
fi
if [ "$action" = install ] || [ -e "$cli" ];then cli_ready;fi
mkdir -p "$apps"
mkdir "$lock" || die 'Another dashboard installation may be running'
tmp=
rollback=no
cleanup() {
  code=$?
  trap - EXIT INT TERM HUP
  if [ "$rollback" = yes ];then
    if [ "$action" = install ] && [ -e "$app" ] && [ ! -e "$tmp/Agent Wake.app" ];then
      mv "$app" "$tmp/rejected.app"
    fi
    if [ -e "$tmp/old.app" ];then mv "$tmp/old.app" "$app";fi
    if [ -f "$tmp/old.sha256" ];then mv -f "$tmp/old.sha256" "$manifest"
    elif [ ! -e "$app" ];then rm -f "$manifest";fi
  fi
  if [ -n "$tmp" ];then rm -rf "$tmp";fi
  rmdir "$lock"
  exit "$code"
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP
verify_old
tmp=$(mktemp -d "$apps/.agent-wake-dashboard.XXXXXXXX")
bundle="$tmp/Agent Wake.app"
if [ "$action" = install ];then
  mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources" "$tmp/AgentWake.iconset"
  cp packaging/Dashboard-Info.plist "$bundle/Contents/Info.plist"
  [ -s dashboard/en.strings ] || die 'Missing English dashboard text'
  for table in dashboard/*.strings;do
    lang=${table##*/}
    lang=${lang%.strings}
    case "$lang" in ''|*[!A-Za-z-]*) die 'Invalid dashboard localization';;esac
    { [ -f "$table" ] && [ ! -L "$table" ]; } || die 'Expected a regular strings file'
    destination="$bundle/Contents/Resources/$lang.lproj"
    mkdir "$destination"
    plutil -convert binary1 -o "$destination/Localizable.strings" "$table"
  done
  xcrun swiftc -parse-as-library -swift-version 5 -Osize -whole-module-optimization \
    -target "$(uname -m)-apple-macos14.0" dashboard/*.swift -o "$bundle/Contents/MacOS/Agent Wake"
  xcrun swift packaging/DashboardIcon.swift "$tmp/AgentWake.iconset"
  iconutil -c icns "$tmp/AgentWake.iconset" -o "$bundle/Contents/Resources/AgentWake.icns"
  codesign --force --options runtime --timestamp=none --sign - "$bundle"
  receipt "$bundle" > "$tmp/new.sha256"
  validate "$bundle" "$tmp/new.sha256"
  cli_ready
  verify_old
fi
if [ -f "$manifest" ];then cp -p "$manifest" "$tmp/old.sha256";fi
rollback=yes
if [ -d "$app" ];then
  mv "$app" "$tmp/old.app"
  rm "$manifest"
fi
if [ "$action" = install ];then
  mv "$bundle" "$app"
  mv "$tmp/new.sha256" "$manifest"
  validate "$app" "$manifest"
  "$cli" dashboard --history init >/dev/null
  rollback=no
  echo "Installed $app"
  echo 'Local archive enabled on first install (100 closures or rearms). A previous pause is respected.'
  echo 'Open the window to enable the optional menu bar icon.'
else
  if [ -x "$cli" ];then "$cli" dashboard --history pause >/dev/null;fi
  rollback=no
  echo 'Dashboard removed. Watches, existing records and other components are unchanged.'
fi
