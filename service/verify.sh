#!/bin/sh
# Offline once Cargo has populated its cache. Never touches the login domain.
set -eu
cd "$(dirname "$0")"
[ "$(uname)" = Darwin ] || { echo 'Requires macOS' >&2; exit 1; }
for entry in install.sh packaging/*.sh tests/*.sh; do sh -n "$entry"; done
plutil -lint packaging/Reader-Info.plist
plutil -lint packaging/Dashboard-Info.plist
cargo fmt -- --check
cargo clippy --locked --release --all-targets --all-features -- -D warnings
cargo test --locked --release
cargo build --locked --release
sh packaging/first-wake.sh --built
limit=$(sh packaging/timeout.sh)
sh packaging/timeout.sh -k 1 5 /usr/bin/true
release="${CARGO_TARGET_DIR:-target}/release"
version=$(plutil -extract CFBundleShortVersionString raw -o - packaging/Reader-Info.plist)
[ "$("$release/agent-wake" --version)" = "agent-wake $version" ] || {
  echo 'CLI and Mail Reader versions differ' >&2
  exit 1
}
sh tests/install.sh --reader
sh tests/install.sh --portable
sh tests/skills.sh
[ "$(plutil -extract CFBundleShortVersionString raw -o - packaging/Dashboard-Info.plist)" = "$version" ]
sh tests/dashboard.sh
if [ "${1:-}" = --benchmark ]; then
  cargo build --locked --release --example latency
  "$limit" 90 "$release/examples/latency" "$release/agent-wake"
fi
