#!/bin/sh
# Use a fake login domain and only a disposable HOME.
set -eu
umask 077
cd "$(dirname "$0")/.."
project=$PWD
realbin="${CARGO_TARGET_DIR:-target}/release/agent-wake"
reader="${CARGO_TARGET_DIR:-target}/release/agent-wake-mail-reader"
case "$realbin" in /*) ;; *) realbin="$project/$realbin";; esac
[ -x "$realbin" ] || exit 1
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export HOME="$scratch/test user"
export CARGO_TARGET_DIR="$scratch/build"
mkdir -p "$HOME" "$scratch/bin" "$CARGO_TARGET_DIR/release"
cp "$realbin" "$CARGO_TARGET_DIR/release/agent-wake"
cp "$reader" "$CARGO_TARGET_DIR/release/agent-wake-mail-reader"
cat > "$scratch/bin/launchctl" <<'STUB'
#!/bin/sh
set -eu
case "$1" in
 print) test -f "$HOME/registered" && cat "$HOME/registered" ;;
 bootstrap)
 if [ -e "$HOME/reject" ]; then rm "$HOME/reject"; exit 1;fi
 test ! -f "$HOME/registered"
 printf 'program = %s/.local/bin/agent-wake\n' "$HOME" > "$HOME/registered";;
 bootout) rm "$HOME/registered";;
 *) exit 5;;
esac
STUB
chmod 700 "$scratch/bin/launchctl"
export PATH="$scratch/bin:$PATH"
[ "$(command -v launchctl)" = "$scratch/bin/launchctl" ]
install_service() { sh "$project/install.sh" "$@"; }
must_fail() { if install_service "$@" >/dev/null 2>&1; then echo "Unexpected success" >&2; exit 1;fi; }
# Refuse unsafe staging paths and partial installs, even before a first run.
mkdir "$scratch/other" "$HOME/.local"
ln -s "$scratch/other" "$HOME/.local/bin"
must_fail install
test -z "$(ls -A "$scratch/other")"
rm "$HOME/.local/bin"
mkdir "$HOME/.local/bin"
chmod 0777 "$HOME/.local/bin"
must_fail install
chmod 0700 "$HOME/.local/bin"
must_fail install extra
install_service
test "$(plutil -extract ProcessType raw "$HOME/Library/LaunchAgents/local.agent-wake.listener.plist")" = Standard
install_service > "$scratch/repeat.log"
grep -q 'Already installed' "$scratch/repeat.log"
# A different executable sharing a path prefix is not this service.
cp "$HOME/registered" "$scratch/good-domain"
sed -i '' 's/agent-wake$/agent-wake-other/' "$HOME/registered"
must_fail uninstall
mv "$scratch/good-domain" "$HOME/registered"
state="$HOME/Library/Application Support/Agent Wake"
mv "$state/results" "$state/prior"
ln -s "$scratch/other" "$state/results"
must_fail install
rm "$state/results"
mv "$state/prior" "$state/results"
ln "$HOME/.local/bin/agent-wake" "$scratch/alias"
must_fail install
rm "$scratch/alias"
mkfifo "$state/.maintenance"
must_fail install
test -p "$state/.maintenance"
rm "$state/.maintenance"
# Optional native helper must install in the disposable account, never the real one.
if [ "${1:-}" = --reader ]; then
  ln -s "$scratch/other" "$HOME/Applications"
  if sh "$project/packaging/reader.sh" >/dev/null 2>&1;then echo 'Linked Applications accepted' >&2;exit 1;fi
  test -z "$(ls -A "$scratch/other")"
  rm "$HOME/Applications"
  sh "$project/packaging/reader.sh"
  app="$HOME/Applications/Agent Wake Mail Reader.app"
  codesign --verify --strict "$app"
  test -s "$app/Contents/Resources/MailReader.icns"
  sh "$project/packaging/reader.sh" > "$scratch/repeat.log"
  grep -q 'Reader already installed' "$scratch/repeat.log"
  fail_reader() {
    if sh "$project/packaging/reader.sh" "$@" >/dev/null 2>&1;then echo 'Unsafe reader install' >&2;exit 1;fi
  }
  manifest="$state/mail-reader.sha256"
  ln "$manifest" "$scratch/reader-link"
  fail_reader
  rm "$scratch/reader-link"
  mkdir "$state/.maintenance"
  fail_reader
  rmdir "$state/.maintenance"
  cp "$manifest" "$scratch/good-manifest"
  printf 'unexpected\n' >> "$manifest"
  fail_reader
  cp "$scratch/good-manifest" "$manifest"
  # Trigger a replacement with a different input digest and simulate an
  # atomic manifest rename failure after the signed app is in place.
  sed -i '' '2s/.*/0000000000000000000000000000000000000000000000000000000000000000/' "$manifest"
  cp "$manifest" "$scratch/replacement-manifest"
  cat > "$scratch/bin/mv" <<'STUB'
#!/bin/sh
case "$1" in */manifest) touch "$HOME/move-rejected"; exit 1 ;; esac
exec /bin/mv "$@"
STUB
  chmod 700 "$scratch/bin/mv"
  fail_reader
  test ! -e "$HOME/move-rejected"
  fail_reader replace-for-consent
  rm "$scratch/bin/mv"
  test -f "$HOME/move-rejected"
  test ! -e "$state/.maintenance"
  cmp "$manifest" "$scratch/replacement-manifest"
  codesign --verify --strict "$app"
  # Exercise the real bundle swap but stub the access check. This fixture
  # cannot open the user's Mail index or trigger a permission prompt.
  cli="$HOME/.local/bin/agent-wake"
  build="$CARGO_TARGET_DIR/release/agent-wake"
  mv "$cli" "$scratch/old-cli"
  mv "$build" "$scratch/old-build"
  cat > "$build" <<'STUB'
#!/bin/sh
set -eu
test "$1" = reader-check
printf x >>"$HOME/checks"
if [ -e "$HOME/fail-all" ];then exit 1;fi
if [ -e "$HOME/deny-new" ] && [ "$(cat "$HOME/checks")" = xx ];then exit 1;fi
echo 'Mail Reader ready (label support: true, routine support: true)'
STUB
  chmod 700 "$build"
  cp "$build" "$cli"
  checked_upgrade() { sh "$project/packaging/reader.sh" upgrade-checked >"$scratch/check.log" 2>&1; }
  touch "$HOME/fail-all"
  if checked_upgrade;then exit 1;fi
  test "$(cat "$HOME/checks")" = x
  cmp "$manifest" "$scratch/replacement-manifest"
  rm "$HOME/checks" "$HOME/fail-all"
  # Exercise a real signing change. A checked upgrade must never move or
  # launch the new identity. Restoring old files cannot restore permission.
  old_inode=$(stat -f %i "$app")
  candidate="$CARGO_TARGET_DIR/release/agent-wake-mail-reader"
  mv "$candidate" "$scratch/matching-reader"
  cp "$realbin" "$candidate"
  if checked_upgrade;then exit 1;fi
  grep -Fq 'Previous reader untouched' "$scratch/check.log"
  test "$(stat -f %i "$app")" = "$old_inode"
  test "$(cat "$HOME/checks")" = x
  cmp "$manifest" "$scratch/replacement-manifest"
  test ! -e "$state/.maintenance"
  codesign --verify --strict "$app"
  mv "$scratch/matching-reader" "$candidate"
  rm "$HOME/checks"
  touch "$HOME/deny-new"
  if checked_upgrade;then exit 1;fi
  grep -Fq 'Previous reader restored and verified' "$scratch/check.log"
  test "$(cat "$HOME/checks")" = xxx
  test ! -e "$state/.maintenance"
  cmp "$manifest" "$scratch/replacement-manifest"
  codesign --verify --strict "$app"
  rm "$HOME/checks" "$HOME/deny-new"
  # An already installed reader still requires a successful capability check.
  cp "$scratch/good-manifest" "$manifest"
  checked_upgrade
  test "$(cat "$HOME/checks")" = x
  mv "$scratch/old-cli" "$cli"
  mv "$scratch/old-build" "$build"
  printf 'changed' >> "$app/Contents/Resources/MailReader.icns"
  if sh "$project/packaging/reader.sh" >/dev/null 2>&1;then echo 'Changed reader accepted' >&2;exit 1;fi
fi
# Two managed builds, an already emitted legacy wait, and a login domain
# rejecting the first replacement. No job should be replayed or resnapshotted.
id=$(uuidgen | tr '[:upper:]' '[:lower:]')
cat > "$state/pending/$id" <<DATA
{"id":"$id","session":"","target":"wait","cwd":"/tmp","source":{"kind":"signal","name":"queued"},"cursor":{"position":8,"binding":"","stamp":"","last":null},"since":0,"until":null,"phase":"armed","emitted":true,"generation":7,"worker":1,"changed":0,"attempts":0,"retry":0,"fault":null,"reader":null}
DATA
printf '#!/bin/sh\nexec "%s" "$@"\n' "$realbin" >"$CARGO_TARGET_DIR/release/agent-wake"
must_fail install
plist="$HOME/Library/LaunchAgents/local.agent-wake.listener.plist"
plutil -replace ProcessType -string Background "$plist"
plutil -replace ThrottleInterval -integer 7 "$plist"
shasum -a 256 "$HOME/.local/bin/agent-wake" "$plist" > "$state/install.sha256"
must_fail upgrade-live
plutil -replace ThrottleInterval -integer 2 "$plist"
shasum -a 256 "$HOME/.local/bin/agent-wake" "$plist" > "$state/install.sha256"
touch "$HOME/reject"
must_fail upgrade-live
test "$(plutil -extract ProcessType raw "$plist")" = Background
test ! -e "$HOME/reject"
test -e "$HOME/registered"
cmp "$realbin" "$HOME/.local/bin/agent-wake"
shasum -c "$state/install.sha256"
install_service upgrade-live
test "$(plutil -extract ProcessType raw "$plist")" = Standard
install_service upgrade-live > "$scratch/repeat.log"
grep -q 'Already installed' "$scratch/repeat.log"
for kv in 'generation 7' 'cursor.position 8' 'emitted true' 'phase armed' 'runtime.restored 2'; do
  key=${kv% *}
  expected=${kv#* }
  test "$(plutil -extract "$key" raw "$state/pending/$id")" = "$expected"
done
cp "$realbin" "$CARGO_TARGET_DIR/release/agent-wake"
install_service upgrade-live
cmp "$realbin" "$HOME/.local/bin/agent-wake"
rm "$state/pending/$id"
touch "$state/pending/job"
must_fail uninstall
rm "$state/pending/job"
echo '# changed' >> "$HOME/Library/LaunchAgents/local.agent-wake.listener.plist"
must_fail uninstall
sed -i '' '$d' "$HOME/Library/LaunchAgents/local.agent-wake.listener.plist"
touch "$HOME/reject"
printf '#!/bin/sh\nexit 0\n' > "$CARGO_TARGET_DIR/release/agent-wake"
must_fail install
test ! -e "$HOME/reject"
test -e "$HOME/registered"
cmp "$realbin" "$HOME/.local/bin/agent-wake"
shasum -c "$state/install.sha256"
touch "$state/results/keep"
install_service uninstall
install_service uninstall
test -e "$state/results/keep"
test ! -e "$HOME/registered"
test ! -e "$HOME/.local/bin/agent-wake"
test ! -e "$state/.maintenance"
