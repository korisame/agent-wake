#!/bin/sh
# Optional, separately consented Mail metadata process. Never changes TCC.
set -eu
umask 077
cd "$(dirname "$0")/.."
app="$HOME/Applications/Agent Wake Mail Reader.app"
root="$HOME/Library/Application Support/Agent Wake"
reader="${CARGO_TARGET_DIR:-target}/release/agent-wake-mail-reader"
manifest="$root/mail-reader.sha256"
die(){ echo "$*" >&2; exit 1; }
{ [ "$(uname)" = Darwin ] && [ "$(id -u)" != 0 ]; } || die 'Run as a macOS login user'
[ "$#" -le 1 ] || die 'Too many arguments'
case "$HOME" in /*) ;; *) die 'Absolute HOME required';; esac
uid=$(id -u)
{ [ -d "$root" ] && [ "$(stat -f '%Lp:%u' "$root")" = "700:$uid" ]; } || die 'Install the CLI first'
for p in "$HOME" "$HOME/Library" "$HOME/Library/Application Support" "$root" "$HOME/Applications" "$app" "$manifest"; do
  [ ! -L "$p" ] || die "Unexpected link at $p"
  if [ -e "$p" ];then
    [ "$(stat -f '%u' "$p")" = "$uid" ] || die "Unexpected owner at $p"
    mode=$(stat -f '%Lp' "$p")
    [ "$((0$mode & 0022))" -eq 0 ] || die "Writable by others at $p"
  fi
done
action=${1:-install}
checked=no
reconsent=no
cli="$HOME/.local/bin/agent-wake"
case "$action" in
  install|uninstall) ;;
  upgrade-checked|replace-for-consent)
    { [ -d "$app" ] && [ -f "$manifest" ]; } || die 'Install and authorize a reader first'
    for p in "$HOME/.local" "$HOME/.local/bin" "$cli"; do
      { [ ! -L "$p" ] && [ "$(stat -f '%u' "$p")" = "$uid" ]; } || die 'Unsafe CLI path'
      mode=$(stat -f '%Lp' "$p")
      [ "$((0$mode & 0022))" -eq 0 ] || die 'Unsafe CLI permissions'
    done
    if [ ! -f "$cli" ] || [ ! -x "$cli" ] || [ "$(stat -f '%l' "$cli")" != 1 ] ||
       ! cmp -s "${CARGO_TARGET_DIR:-target}/release/agent-wake" "$cli";then
      die 'Install the matching CLI first'
    fi
    case "$action" in
      upgrade-checked) checked=yes ;;
      replace-for-consent) reconsent=yes ;;
    esac
    action=install
    ;;
  *) die 'Usage: sh packaging/reader.sh [install|upgrade-checked|replace-for-consent|uninstall]';;
esac
requirement() {
  # For locally signed builds this is normally a hash of this exact build.
  # Read the requirement without launching the app or registering the bundle.
  /usr/bin/codesign --display -r- "$1" 2>/dev/null |
    /usr/bin/sed -nE 's/^(# )?designated => //p'
}
same_identity() {
  installed=$(requirement "$app") || return 1
  proposed=$(requirement "$bundle") || return 1
  [ -n "$installed" ] && [ "$installed" = "$proposed" ] &&
    /usr/bin/codesign --verify --strict -R="$installed" "$app" &&
    /usr/bin/codesign --verify --strict -R="$installed" "$bundle"
}
probe() {
  sh packaging/timeout.sh -k 3 35 "$cli" reader-check
}
ready() {
  result=$(probe) || return 1
  [ "$result" = 'Mail Reader ready (label support: true, routine support: true)' ]
}
if [ "$action" = install ]; then
  { [ -f "$reader" ] && [ -x "$reader" ] && [ ! -L "$reader" ]; } || die 'Build the release first'
fi
mkdir -p "$HOME/Applications"
lock="$root/.maintenance"
mkdir "$lock" || die 'Another install or recovery is pending'
tmp=''
rollback=no
cleanup() {
  result=$?
  trap - EXIT INT TERM HUP
  if [ "$rollback" = yes ] || { [ -n "$tmp" ] && [ -d "$tmp/old.app" ] && [ ! -e "$app" ]; }; then
    # An existing app is moved only after verifying its manifest and signature.
    # Keep a failed candidate separate while restoring the previous pair.
    if [ -e "$app" ]; then mv "$app" "$tmp/rejected.app"; fi
    if [ -d "$tmp/old.app" ]; then
      mv "$tmp/old.app" "$app"
      mv "$tmp/old-manifest" "$manifest"
      if [ "$checked" = yes ]; then
        codesign --verify --strict "$app"
        if probe >/dev/null; then
          echo 'Previous reader restored and verified' >&2
        else
          echo 'Previous reader restored. Check Mail access before relying on it.' >&2
        fi
      fi
    else
      rm -f "$manifest"
    fi
  fi
  if [ -n "$tmp" ] && [ ! -e "$tmp/old.app" ]; then rm -rf "$tmp"; fi
  rmdir "$lock"
  exit "$result"
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP
if [ -e "$app" ] || [ -e "$manifest" ];then
  { [ -f "$manifest" ] && [ -f "$app/Contents/MacOS/agent-wake-mail-reader" ]; } || die 'Incomplete reader install'
  { [ "$(stat -f '%l' "$manifest")" = 1 ] && [ "$(stat -f '%z' "$manifest")" -le 8192 ]; } || die 'Invalid reader manifest'
  [ "$(wc -l < "$manifest")" -eq 2 ] || die 'Incomplete reader manifest'
  sed -n '2p' "$manifest" | grep -Eq '^[0-9a-f]{64}$' || die 'Invalid reader digest'
  for p in "$app/Contents" "$app/Contents/MacOS" "$app/Contents/MacOS/agent-wake-mail-reader"; do
    { [ ! -L "$p" ] && [ "$(stat -f '%u' "$p")" = "$uid" ]; } || die "Unexpected reader component at $p"
    mode=$(stat -f '%Lp' "$p")
    [ "$((0$mode & 0022))" -eq 0 ] || die "Writable reader component at $p"
  done
  [ "$(stat -f '%l' "$app/Contents/MacOS/agent-wake-mail-reader")" = 1 ] || die 'Unexpected hard link'
  [ "$(shasum -a 256 "$app/Contents/MacOS/agent-wake-mail-reader")" = "$(head -1 "$manifest")" ] || die 'Reader changed locally'
  codesign --verify --strict "$app"
  if [ "$action" = install ] && [ "$(shasum -a 256 "$reader" | cut -d' ' -f1)" = "$(sed -n '2p' "$manifest")" ]; then
    if [ "$checked" = yes ]; then ready || die 'Check current reader capabilities and consent';fi
    echo 'Reader already installed'
    exit 0
  fi
  processes=$(ps -axww -o comm=)
  if printf '%s\n' "$processes" | grep -Fx "$app/Contents/MacOS/agent-wake-mail-reader" >/dev/null;then die 'Active Mail readers, defer change';fi
  if [ "$checked" = yes ]; then
    probe >/dev/null || die 'Current reader unavailable. Resolve consent before upgrading.'
  elif [ "$action" = install ] && [ "$reconsent" != yes ];then
    die 'Existing reader differs. Use upgrade-checked to check identity and access first.'
  fi
elif [ "$action" = uninstall ]; then echo 'Already uninstalled'; exit 0;fi
if [ "$action" = uninstall ]; then
  /usr/bin/trash "$app"
  rm "$manifest"
  echo 'Reader removed. Remove any associated Full Disk Access entry in System Settings.'
  exit 0
fi
tmp=$(mktemp -d "$HOME/Applications/.agent-wake.XXXXXXXX")
bundle="$tmp/Agent Wake Mail Reader.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources" "$tmp/MailReader.iconset"
install -m 700 "$reader" "$bundle/Contents/MacOS/agent-wake-mail-reader"
cp packaging/Reader-Info.plist "$bundle/Contents/Info.plist"
plutil -lint "$bundle/Contents/Info.plist"
sh packaging/timeout.sh -k 3 90 xcrun swift packaging/MailReaderIcon.swift "$tmp/MailReader.iconset"
iconutil -c icns "$tmp/MailReader.iconset" -o "$bundle/Contents/Resources/MailReader.icns"
codesign --force --options runtime --timestamp=none --sign "${AGENT_WAKE_SIGN_IDENTITY:--}" "$bundle"
codesign --verify --strict "$bundle"
if [ -e "$app" ];then
  if [ "$checked" = yes ];then
    # Even a brief launch of a different identity at the original path may
    # invalidate existing consent. File rollback cannot recover that grant.
    same_identity || die 'Signing requirement changed or unavailable. Previous reader untouched. Plan a manual replace-for-consent with the owner present.'
  fi
  processes=$(ps -axww -o comm=)
  if printf '%s\n' "$processes" | grep -Fx "$app/Contents/MacOS/agent-wake-mail-reader" >/dev/null;then die 'Mail Reader became active, defer change';fi
  cp -p "$manifest" "$tmp/old-manifest"
  mv "$app" "$tmp/old.app"
fi
rollback=yes
mv "$bundle" "$app"
{ shasum -a 256 "$app/Contents/MacOS/agent-wake-mail-reader"; shasum -a 256 "$reader" | cut -d' ' -f1; } >"$tmp/manifest"
mv "$tmp/manifest" "$manifest"
codesign --verify --strict "$app"
if [ "$checked" = yes ];then
  ready || die 'New Mail Reader failed the access or capabilities check'
fi
rollback=no
if [ -d "$tmp/old.app" ]; then /usr/bin/trash "$tmp/old.app";fi
if [ "$reconsent" = yes ];then
  echo 'Reader replaced. The owner must confirm access in System Settings and run agent-wake reader-check.'
  exit 0
fi
echo "Installed $app. Grant access only in System Settings if needed."
