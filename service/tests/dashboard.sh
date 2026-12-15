#!/bin/sh
# Run the installed CLI and the packaged app tests with spaces in HOME.
set -eu
umask 077
cd "$(dirname "$0")/.."
release=${CARGO_TARGET_DIR:-target}/release
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
trap 'exit 1' INT TERM HUP
home="$temp/Mac user"
mkdir -p "$home/.local/bin"
touch "$home/.dashboard-fixture"
cli="$home/.local/bin/agent-wake"
app="$home/Applications/Agent Wake.app"
state="$home/Library/Application Support/Agent Wake"
install -m 700 "$release/agent-wake" "$cli"
run() { HOME="$home" "$cli" dashboard "$@"; }
setup() { HOME="$home" sh packaging/dashboard.sh "$@"; }
deny() { if "$@" > "$temp/refused" 2>&1;then echo 'Expected refusal' >&2;exit 1;fi; }
run | grep -q '"history":"off"'
shasum -a 256 "$cli" > "$state/install.sha256"
mkdir -p "$home/Applications"
ln -s "$state" "$app"
deny setup install
test -L "$app"
rm "$app"
mkdir "$app"
echo 'Unmanaged' > "$app/local"
deny setup install
test "$(cat "$app/local")" = Unmanaged
rm "$app/local"
rmdir "$app"
setup install
codesign --verify --strict "$app"
test -s "$app/Contents/Resources/AgentWake.icns"
test -x "$app/Contents/MacOS/Agent Wake"
run | grep -q '"history":"enabled"'
test "$(stat -f '%Lp' "$state/dashboard-history.json")" = 600

xcrun swiftc -parse-as-library -swift-version 5 -warnings-as-errors \
  -target "$(uname -m)-apple-macos14.0" dashboard/Localization.swift dashboard/Model.swift dashboard/Monitor.swift \
  dashboard/Style.swift dashboard/List.swift dashboard/Folder.swift dashboard/Dashboard.swift \
  tests/DashboardTests.swift -o "$temp/Agent Wake tests"
AW_TEST_HOME="$home" AW_TEST_BUNDLE="$app" "$temp/Agent Wake tests"

# Modified, writable or linked language tables must never be silently removed.
table="$app/Contents/Resources/it.lproj/Localizable.strings"
# Some macOS versions forbid creating a hard link from a signed app.
# Prepare both links outside it, then swap in the test copy.
mv "$table" "$temp/original.strings"
cat "$temp/original.strings" > "$temp/copy.strings"
ln "$temp/copy.strings" "$temp/second-link"
mv "$temp/copy.strings" "$table"
deny setup uninstall
rm "$temp/second-link"
chmod 622 "$table"
deny setup uninstall
rm "$table"
ln -s "$temp/original.strings" "$table"
deny setup uninstall
test -L "$table"
rm "$table"
echo 'Retain' > "$table"
deny setup install
test "$(cat "$table")" = Retain
mv "$temp/original.strings" "$table"
codesign --verify --strict "$app"

run --history pause >/dev/null
setup install
run | grep -q '"history":"paused"'
echo 'Keep this file' > "$app/Contents/local"
deny setup uninstall
test -s "$app/Contents/local"
rm "$app/Contents/local"
mv "$cli" "$cli.real"
ln -s "$cli.real" "$cli"
deny setup install
rm "$cli"
mv "$cli.real" "$cli"
run --history enable >/dev/null
echo 'Retain' > "$state/keep"
setup uninstall
test ! -e "$app"
test ! -e "$state/dashboard.sha256"
test -e "$state/keep"
run | grep -q '"history":"paused"'
setup uninstall
test -x "$cli"
test -z "$(find "$home/Applications" -mindepth 1 -print -quit)"
echo 'Dashboard install, preservation and removal passed'
